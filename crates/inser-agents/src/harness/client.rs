//! Ce que le mode Agents demande à termorcharness (port de `harness/client.ts`).
//!
//! Un [`HarnessClient`] est une poignée clonable sur un [`HarnessTransport`] : le vrai daemon
//! ([`super::core::CoreTransport`], via `inser-core`) ou le harness simulé
//! ([`super::mock::MockHarness`]). Chaque méthode typée est un appel `harness_*` du contrat, ses
//! paramètres tels quels ; une erreur est le message du harness (`Err(String)`), tel quel.
//!
//! Les futurs rendus sont `Send + 'static` : on les attend depuis `cx.spawn` sans bloquer.

use inser_core::i18n::tr;
use inser_core::harness::RelayAccount;
use inser_core::tr_format;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::FutureExt;
use futures::future::BoxFuture;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::contract::*;

mod mcp;
pub use mcp::*;
mod mcp_auth;
pub use mcp_auth::*;

/// US21 · Aperçu et libération d'une copie gérée (`harness/release.rs`).
#[path = "release.rs"]
pub mod release;
/// Revenir à un message, et ce qu'une suppression laisse (`harness/turn_history.rs`).
#[path = "turn_history.rs"]
pub mod turn_history;
/// US21 · Hôte de libération simulé, strict, en mémoire (tests seulement).
#[cfg(test)]
#[path = "release_double.rs"]
pub(crate) mod release_double;

/// Résultat d'un appel : la valeur, ou le message d'erreur du harness tel quel.
pub type HarnessResult<T> = Result<T, String>;
/// Futur d'un appel au harness.
pub type HarnessFuture<T> = BoxFuture<'static, HarnessResult<T>>;

/// Ce que la clé prouve du premier tour, indépendamment de l'état actuel de la session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GoalStartProof {
    Preparing,
    TurnStarted,
}

/// Méthodes propres à inser, hors du contrat, que le transport sert lui-même.
pub mod inser_methods {
    /// `harness_flags_file_set` (inser-core `harness::flags_file`).
    pub const FLAGS_FILE_SET: &str = "harness_flags_file_set";
    /// `local_activity` (inser-core `local_activity`).
    pub const LOCAL_ACTIVITY: &str = "local_activity";
    pub const BASH_ACTIVITY: &str = "bash_activity";
    /// `harness_diagnose` (inser-core `harness`).
    pub const DIAGNOSE: &str = "harness_diagnose";
    /// `harness_methods` (inser-core `harness`) : les noms des méthodes du daemon qui tourne.
    pub const METHODS: &str = "harness_methods";
    pub const TRUST_STATUS: &str = "inser_trust_status";
}

/// Le daemon Bash RPC 4 n'a pas `server_methods`. Son compte partiel et son tableau MCP
/// vide n'offrent pas les opérations de gestion du noyau. Seules les lectures et commandes
/// effectivement exploitables par inser sont annoncées ici.
pub(crate) const BASH_METHODS: &[&str] = &[
    "harness_status", "harness_engines", "harness_models", "harness_folder_kind",
    "harness_journal", "harness_transcript", "harness_session_folder", "harness_changes",
    "harness_start", "harness_send", "harness_resume", "harness_stop", "harness_interrupt",
    "harness_close", "harness_answer",
];

pub(crate) const TURN_CHANGES_METHOD: &str = "harness_turn_changes";
pub(crate) const SET_TURN_RETENTION_METHOD: &str = "harness_set_turn_retention";

/// Dit ce qu'est devenu un message envoyé sous une clé.
pub(crate) const SEND_ADMISSION_METHOD: &str = "harness_send_admission";

pub(crate) const REWRITE_TEXT_METHOD: &str = "harness_rewrite_text";
/// Les skills et commandes qu'une session peut appeler.
pub(crate) const CATALOG_METHOD: &str = "harness_catalog";

/// Chaque groupe exige son annonce de session dans `harness_status`.
pub(crate) const BASH_ANNOUNCED: &[&str] = &[
    "harness_send_fresh", SEND_ADMISSION_METHOD, "harness_stop_turn",
    "harness_steer", "harness_interrupt_agent", REWRITE_TEXT_METHOD,
    "harness_list_dir", "harness_read_file", CATALOG_METHOD, super::policy::POLICY_METHOD, super::policy::AUDIT_METHOD,
    super::policy::AUDIT_NOTE_METHOD,
    super::roots::RESTORE_METHOD, "harness_card_payload",
    turn_history::KEPT_COPIES_METHOD,
    super::managed::START, super::managed::CHECK, super::managed::RESUME,
    super::native_import::CHECK_METHOD,
    release::PREVIEW_METHOD, release::RELEASE_METHOD,
    turn_history::TURN_ATTACHMENTS_METHOD,
    TURN_CHANGES_METHOD, SET_TURN_RETENTION_METHOD,
    turn_history::CONVERSATION_HISTORY_METHOD, turn_history::UNDO_CONVERSATION_METHOD, turn_history::REDO_CONVERSATION_METHOD,
    turn_history::FORK_CONVERSATION_METHOD, turn_history::CONVERSATION_FORK_RECEIPT_METHOD,
];

/// Ce qu'un abonnement reçoit : une update du contrat, ou un événement propre à inser.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum HarnessEvent {
    Update(Update),
    /// La révision Bash compte les éditions, pas les événements du journal.
    ConversationChanged { update: Update, revision: u64 },
    /// Événement du service sans mise à jour pour cette version, à compter dans le flux.
    Ignored,
    /// Le daemon Bash n'attribue pas de séquence à ses entrées en direct.
    TranscriptDirty { task_id: String, entries: Vec<Value> },
    /// Le daemon s'est arrêté après l'abonnement : plus aucune update ne viendra.
    Lost,
}

impl HarnessEvent {
    /// Lit un événement brut du canal du daemon (`harnessLost`, sinon une `Update`). La mise à
    /// jour du harness ne passe pas par lui : voir [`crate::harness::update`].
    pub fn from_value(mut value: Value) -> Option<Self> {
        match value.get("type").and_then(Value::as_str) {
            Some("harnessLost") => Some(Self::Lost),
            Some("transcriptChanged") if value["conversationHistoryRevision"].is_u64() => {
                let revision = value["conversationHistoryRevision"].as_u64()?;
                let update = serde_json::from_value(value).ok()?;
                Some(Self::ConversationChanged { update, revision })
            }
            Some("entries") if value.get("seq").is_none() => {
                let task_id = value.get("taskId")?.as_str()?.to_string();
                let Value::Array(entries) = value.get_mut("entries")?.take() else { return None };
                Some(Self::TranscriptDirty { task_id, entries })
            }
            _ => {
                // Ce que l'agent écrit en direct dans Bash : le même texte que celui du Kernel.
                if value["type"] == "delta" && value["kind"] == "progress" {
                    value["kind"] = "text".into();
                }
                serde_json::from_value(value).ok().map(Self::Update)
            }
        }
    }
}

/// Fonction appelée pour chaque événement d'un abonnement, depuis n'importe quel fil.
pub type EventSink = Arc<dyn Fn(HarnessEvent) + Send + Sync>;

/// La séquence appartient au flux du propriétaire, pas au journal d'une tâche.
pub type ProjectionEvent = HarnessResult<(Option<u64>, HarnessEvent)>;
pub type ProjectionSink = Arc<dyn Fn(ProjectionEvent) + Send + Sync>;

/// Abonnement ouvert : l'état au moment de l'abonnement ; `unsubscribe` coupe le flux.
pub struct Subscription {
    pub snapshot: Snapshot,
    /// Seulement les sessions explicitement marquées par le daemon Bash.
    pub(crate) conversation_revisions: std::collections::HashMap<String, u64>,
    #[cfg(target_os = "macos")]
    pub(crate) reading: Option<Arc<inser_core::harness::service::Reading>>,
    #[cfg(target_os = "macos")]
    pub(crate) replay_after: Option<u64>,
    open: Arc<AtomicBool>,
}

impl Subscription {
    pub fn new(snapshot: Snapshot, open: Arc<AtomicBool>) -> Self {
        Self {
            snapshot, open,
            conversation_revisions: Default::default(),
            #[cfg(target_os = "macos")]
            reading: None,
            #[cfg(target_os = "macos")]
            replay_after: None,
        }
    }

    pub(crate) fn persistent(&self) -> bool {
        #[cfg(target_os = "macos")]
        return self.reading.is_some();
        #[cfg(not(target_os = "macos"))]
        false
    }

    /// Plus aucun événement ne sera livré au puits de cet abonnement.
    pub fn unsubscribe(&self) {
        self.open.store(false, Ordering::SeqCst);
    }

    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::SeqCst)
    }
}

impl std::fmt::Debug for Subscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Subscription").field("snapshot", &self.snapshot).field("open", &self.is_open()).finish()
    }
}

/// Enveloppe un puits pour qu'il se taise après `unsubscribe` (et après `Lost`).
pub fn gated_sink(sink: EventSink) -> (EventSink, Arc<AtomicBool>) {
    let open = Arc::new(AtomicBool::new(true));
    let gate = open.clone();
    let gated: EventSink = Arc::new(move |event| {
        if !gate.load(Ordering::SeqCst) {
            return;
        }
        if event == HarnessEvent::Lost {
            gate.store(false, Ordering::SeqCst);
        }
        sink(event);
    });
    (gated, open)
}

/// Le canal vers un harness : un appel nommé et l'abonnement. Implémenté par le daemon réel
/// (`CoreTransport`) et par le mock. Les méthodes propres à inser ([`inser_methods`]) passent
/// aussi par `call`.
pub trait HarnessTransport: Send + Sync + 'static {
    /// Transport des commandes de cette décision, même si leurs paramètres arrivent plus tard.
    fn for_decision(&self) -> Option<Arc<dyn HarnessTransport>> {
        None
    }
    /// Un appel `harness_*` (ou une méthode d'[`inser_methods`]), paramètres JSON tels quels.
    fn call(&self, method: &str, params: Value) -> HarnessFuture<Value>;
    /// Un tour avec une destination à vérifier. Un transport qui l'ignore ne doit pas l'envoyer.
    fn relay(&self, _method: &str, _params: Value, _to: RelayAccount) -> HarnessFuture<Value> {
        futures::future::ready(Err(inser_core::harness::account_refusal().into())).boxed()
    }
    /// `subscribe` : le snapshot, puis les événements livrés à `sink` jusqu'à `unsubscribe`.
    fn subscribe(&self, sink: EventSink) -> HarnessFuture<Subscription>;
    /// Les transports liés ne possèdent ni preuve ni séquence de service.
    fn subscribe_from(
        &self,
        #[cfg(target_os = "macos")] _proof: Option<inser_core::harness::service::ResumeProof>,
        sink: ProjectionSink,
    ) -> HarnessFuture<Subscription> {
        self.subscribe(Arc::new(move |event| sink(Ok((None, event)))))
    }
    /// Un rattachement au service a commencé, même si l'instantané manque encore.
    fn attaching_to_service(&self) -> bool {
        false
    }
    /// Le harness simulé, s'il l'est (tests et exemples).
    fn as_mock(&self) -> Option<&super::mock::MockHarness> {
        None
    }
    /// `true` pour le daemon réel (redémarrage possible : `harness_stop` d'inser-core).
    fn is_real(&self) -> bool {
        false
    }
}

/// Réponse à la variante vérifiée uniquement. Une ancienne réponse texte ne suffit pas.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VerifiedSessionFolder {
    pub task_id: String,
    pub created: i64,
    pub created_ms: i64,
    pub origin: String,
    pub folder: String,
    pub identity: String,
}

/// Un événement du journal (`harness_journal`) : une charge de plus de 4096 caractères arrive
/// coupée, sous `{ truncated }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalEvent {
    pub seq: i64,
    pub ts_ms: i64,
    pub task_id: String,
    #[serde(default)]
    pub turn: Option<i64>,
    pub kind: String,
    #[serde(default)]
    pub payload: Map<String, Value>,
}

/// Paramètres de `harness_journal`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalCall {
    pub limit: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_seq: Option<i64>,
}

/// Plage lue dans les historiques locaux : `[since_ms, until_ms]`, en ms UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalActivityCall {
    pub since_ms: i64,
    pub until_ms: i64,
}

/// Les deux commandes internes partagent la représentation exacte des tranches d'Inser.
pub use inser_core::local_activity::{ProviderSlots as LocalProvider, Report as LocalActivity, Slot as LocalSlot};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagnosticStatus {
    Ok,
    Failed,
    Skipped,
}

/// Une étape du diagnostic du harness : `detail` tient sur une ligne, `excerpt` est le texte technique.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticStep {
    pub id: String,
    pub label: String,
    pub status: DiagnosticStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
}

/// Ce que `harness_diagnose` (propre à inser) rend quand la fenêtre ne joint plus le harness.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessDiagnosis {
    pub steps: Vec<DiagnosticStep>,
    #[serde(default)]
    pub log_path: Option<String>,
    #[serde(default)]
    pub local: bool,
}

/// `harness_undo_turn` et `harness_redo_turn` (`turnEditProtocol` 1) : `taskId` seul. Le tour
/// attendu reste côté client : le contrat ne le porte pas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct TurnEditCall {
    task_id: String,
}

/// Ce que l'hôte rend d'une édition : le tour retiré ou rétabli et sa consigne.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnEditResult {
    pub turn: u32,
    pub prompt: String,
}

/// Une édition reçue, rapprochée du tour que le client avait observé au sommet. `matches` faux :
/// l'hôte a agi sur un autre tour (accès concurrent) ; l'effet est fait, à relire avant tout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnEditReceipt {
    pub turn: u32,
    pub prompt: String,
    pub matches: bool,
}

pub use inser_core::harness::is_task_id;

/// Les sessions d'orcli partagent parfois le même journal. Leur préfixe et celui de leurs
/// travailleurs ne doivent pas faire charger leurs conversations dans la fenêtre.
pub(crate) fn desktop_task(id: &str) -> bool {
    is_task_id(id) && !id.starts_with("desk-cli-")
}

/// Un identifiant de tâche neuf, comme la fenêtre de termorcharness le fabrique : `desk-<ms>-<6 hex>`.
pub fn new_task_id(now_ms: i64, random: f64) -> String {
    let suffix = (random * 0xffffff as f64).floor() as u32;
    format!("desk-{now_ms}-{suffix:06x}")
}

/// [`new_task_id`] à l'heure et au hasard du moment.
pub fn fresh_task_id() -> String {
    new_task_id(crate::now_ms(), rand::random::<f64>())
}

/// Orcharness répond en anglais, avec ou sans le nom de la méthode. Les anciens
/// paquets répondent en français. Éviter de confondre deux méthodes de même préfixe.
pub fn unknown_method(error: &str, method: &str) -> bool {
    let error = error.trim();
    error == "unknown method" || ["méthode inconnue :", "unknown method:"].iter().any(|prefix| {
        error.rsplit_once(prefix).is_some_and(|(_, name)| name.trim() == method)
    })
}

fn decode<T: DeserializeOwned>(value: Value) -> HarnessResult<T> {
    serde_json::from_value(value).map_err(|e| tr_format!("Could not read the harness response: {e}", "réponse illisible du harness : {e}"))
}

fn encode<P: Serialize>(params: &P) -> Value {
    serde_json::to_value(params).unwrap_or(Value::Null)
}

/// Poignée typée sur un harness. Clonable, `Send + Sync`.
#[derive(Clone)]
pub struct HarnessClient(
    Arc<dyn HarnessTransport>,
    Option<Arc<RelayAccount>>,
    Option<Arc<dyn HarnessTransport>>,
    /// Qui agit, quand ce n'est pas la personne devant l'écran : le journal d'audit le note.
    Option<super::AuditActor>,
);

impl std::fmt::Debug for HarnessClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_real() { "HarnessClient(core)" } else { "HarnessClient(mock)" })
    }
}

macro_rules! rpc {
    ($(#[$doc:meta])* $name:ident($p:ident: $pt:ty) -> $rt:ty = $method:literal) => {
        $(#[$doc])*
        pub fn $name(&self, $p: $pt) -> HarnessFuture<$rt> {
            self.typed($method, encode(&$p))
        }
    };
    ($(#[$doc:meta])* $name:ident() -> $rt:ty = $method:literal) => {
        $(#[$doc])*
        pub fn $name(&self) -> HarnessFuture<$rt> {
            self.typed($method, Value::Null)
        }
    };
}

impl HarnessClient {
    pub fn new(transport: impl HarnessTransport) -> Self {
        Self(Arc::new(transport), None, None, None)
    }

    pub fn from_arc(transport: Arc<dyn HarnessTransport>) -> Self {
        Self(transport, None, None, None)
    }

    /// Conserver l'identité du transport global pour les abonnements et les
    /// comparaisons. Une copie différée garde le droit de sa décision initiale.
    pub(super) fn at_decision(mut self) -> Self {
        if self.2.is_none() {
            self.2 = self.0.for_decision();
        }
        self
    }

    /// Poignée privée du seul envoi confirmé. La garde n'entre ni dans le JSON ni dans le journal.
    pub(crate) fn for_relay(mut self, to: RelayAccount) -> Self {
        self.1 = Some(Arc::new(to));
        self.at_decision()
    }

    /// La même poignée, pour un appareil associé ou un client MCP. Ne dit rien pour la personne.
    pub(crate) fn acting_for(mut self, actor: Option<super::AuditActor>) -> Self {
        self.3 = actor;
        self
    }

    pub fn transport(&self) -> &Arc<dyn HarnessTransport> {
        &self.0
    }

    /// Le harness simulé derrière ce client, s'il l'est.
    pub fn mock(&self) -> Option<&super::mock::MockHarness> {
        self.0.as_mock()
    }

    pub fn is_real(&self) -> bool {
        self.0.is_real()
    }

    /// Même transport (comparaison d'identité, comme `client !== subscribedClient`).
    pub fn same(&self, other: &HarnessClient) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Appel brut.
    pub fn call(&self, method: &str, mut params: Value) -> HarnessFuture<Value> {
        if let (Some(actor), Some(params)) = (self.3.filter(|_| super::ACTED.contains(&method)), params.as_object_mut()) {
            params.insert("actor".into(), serde_json::json!(actor));
        }
        let transport = self.2.as_ref().unwrap_or(&self.0);
        match &self.1 {
            Some(to) => transport.relay(method, params, (**to).clone()),
            None => transport.call(method, params),
        }
    }

    pub(crate) fn bash_changes(&self, call: TaskCall) -> HarnessFuture<(Changes, Option<TurnChangesIndex>)> {
        self.call("harness_changes", encode(&call)).map(|result| {
            let mut value = result.map_err(super::bash::explain)?;
            // Une extension absente ou illisible n’empêche pas d’afficher le diff du dossier.
            let turns = value.get_mut("turnChanges")
                .and_then(|v| decode::<TurnChangesIndex>(v.take()).ok())
                .filter(TurnChangesIndex::valid);
            Ok((decode(value)?, turns))
        }).boxed()
    }

    pub(crate) fn bash_turn_changes(&self, call: TurnChangesCall) -> HarnessFuture<TurnChanges> {
        self.typed(TURN_CHANGES_METHOD, encode(&call))
    }

    pub(crate) fn set_turn_retention(&self, call: TurnRetentionCall) -> HarnessFuture<TurnRetentionReceipt> {
        self.typed(SET_TURN_RETENTION_METHOD, encode(&call))
    }

    pub(super) fn typed<T: DeserializeOwned + Send + 'static>(&self, method: &str, params: Value) -> HarnessFuture<T> {
        self.call(method, params).map(|r| r.map_err(super::bash::explain).and_then(decode)).boxed()
    }

    pub(super) fn unit(&self, method: &str, params: Value) -> HarnessFuture<()> {
        self.call(method, params).map(|r| r.map_err(super::bash::explain).map(|_| ())).boxed()
    }

    /// `subscribe` : le snapshot et le flux d'updates (la seule liste des tâches).
    pub fn subscribe(&self, sink: EventSink) -> HarnessFuture<Subscription> {
        self.0.subscribe(sink)
    }

    pub(crate) fn subscribe_from(
        &self,
        #[cfg(target_os = "macos")] proof: Option<inser_core::harness::service::ResumeProof>,
        sink: ProjectionSink,
    ) -> HarnessFuture<Subscription> {
        self.0.subscribe_from(
            #[cfg(target_os = "macos")]
            proof,
            sink,
        )
    }

    /// La liste durable, archives comprises pour la page de restauration.
    pub fn sessions(&self) -> HarnessFuture<Vec<SessionListing>> {
        self.typed("harness_sessions", serde_json::json!({"includeArchived":true}))
    }

    rpc!(/// Travailleurs et plans du coordinateur.
        workers(call: TaskCall) -> WorkerSessions = "harness_workers");
    rpc!(/// État des plans, y compris en l'absence de `harness_workers`.
        plan_state(call: TaskCall) -> PlanControlState = "harness_plan_state");
    rpc!(/// Suspend ou reprend l'admission de nouveaux travailleurs.
        plan_control(call: PlanControl) -> PlanControlState = "harness_plan_control");

    rpc!(/// `harness_start` : crée la tâche et lance son premier tour.
        start(call: StartCall) -> TaskView = "harness_start");
    pub(crate) fn start_reader(&self, call: StartCall, reader: WorktreeReader) -> HarnessFuture<TaskView> {
        #[derive(serde::Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Read {
            #[serde(flatten)]
            start: StartCall,
            worktree_reader: WorktreeReader,
        }
        self.typed("harness_start", encode(&Read { start: call, worktree_reader: reader }))
    }
    /// Départ avec droits par dossier. L'appelant a lu les deux annonces et vérifie la réponse.
    pub(crate) fn start_rooted(&self, call: &super::roots::RootedStart) -> HarnessFuture<super::roots::RootedTask> {
        self.typed("harness_start", encode(call))
    }

    /// Départ hors ligne : `true` si l'hôte a confirmé la session et qu'elle est hors ligne.
    pub(crate) fn start_offline(&self, call: &super::roots::OfflineStart) -> HarnessFuture<bool> {
        let task = call.start.task_id.clone();
        self.call("harness_start", encode(call))
            .map(move |answer| answer.map_err(super::bash::explain).map(|raw| raw["offline"] == true && raw["taskId"].as_str() == Some(&task)))
            .boxed()
    }

    rpc!(/// `harness_root_restore` : annule ce que la tâche a fait dans un dossier supplémentaire.
        restore_root(call: super::roots::RootRestoreCall) -> super::roots::RootRestoreResult = "harness_root_restore");

    /// La consigne vide empêche tout départ ordinaire si un hôte ignore le champ `goal`.
    pub(crate) fn start_goal(&self, call: &GoalStartCall) -> HarnessFuture<TaskView> {
        self.typed("harness_start", encode(call))
    }

    /// Après une réponse perdue, seule une admission de cette clé pour cette tâche, en
    /// préparation ou déjà partie, confirme le départ. Tout autre résultat reste incertain.
    pub(crate) fn goal_start_proof(&self, call: &GoalStartCall) -> HarnessFuture<Option<GoalStartProof>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Admission {
            admitted: bool,
            task_id: Option<String>,
            state: Option<String>,
            turn_started: Option<bool>,
        }
        let expected = call.start.task_id.clone();
        let key = serde_json::json!({ "idempotencyKey": call.idempotency_key });
        self.typed::<Admission>("harness_start_admission", key).map(move |answer| {
            answer.map(|a| {
                if !a.admitted || a.task_id.as_ref() != Some(&expected) {
                    return None;
                }
                match (a.state.as_deref(), a.turn_started) {
                    (Some("starting"), Some(false)) => Some(GoalStartProof::Preparing),
                    (Some("started"), Some(true)) => Some(GoalStartProof::TurnStarted),
                    _ => None,
                }
            })
        }).boxed()
    }

    /// `harness_send` : un nouveau tour sur une tâche ouverte (`idle`).
    pub fn send(&self, call: SendCall) -> HarnessFuture<()> {
        self.unit("harness_send", encode(&call))
    }

    /// `harness_send_admission` : la session a-t-elle pris un message sous cette clé ? Lecture seule.
    /// Un refus (session inconnue, daemon plus ancien) ne prouve rien.
    pub(crate) fn send_admitted(&self, task_id: &str, key: &str) -> HarnessFuture<bool> {
        #[derive(Deserialize)]
        struct Admission {
            admitted: bool,
        }
        let call = serde_json::json!({ "taskId": task_id, "idempotencyKey": key });
        self.typed::<Admission>("harness_send_admission", call).map(|answer| answer.map(|a| a.admitted)).boxed()
    }

    /// `harness_steer` : une consigne pour le tour en cours, jamais un nouveau tour (`harness_send`
    /// n'est pas appelé). Un texte ou un tour hors contrat est refusé ici, sans appel : l'appelant
    /// les vérifie avant (`AgentsStore::steer_turn`), un `Err` valant sinon réponse perdue. Une
    /// réponse illisible arrive en `Err` : l'appel est parti, son effet reste à vérifier.
    pub fn steer(&self, call: SteerTurn) -> HarnessFuture<SteerResult> {
        if let Some(reason) = steer_text_refusal(&call.text).or_else(|| {
            (call.expected_turn == 0).then(|| tr("Unknown turn: read the thread again.", "Tour inconnu : relis le fil.").to_string())
        }) {
            return futures::future::ready(Err(reason)).boxed();
        }
        self.typed("harness_steer", encode(&call))
    }
    /// `harness_rewrite_text` (`rewriteTextProtocol` 1). Un texte vide ou trop long ne part pas.
    pub fn rewrite_text(&self, call: RewriteText) -> HarnessFuture<RewrittenText> {
        if call.text.trim().is_empty() || call.text.len() > REWRITE_TEXT_MAX || call.instructions.len() > REWRITE_INSTRUCTIONS_MAX {
            return futures::future::ready(Err(tr("This text is too long for the model.", "Ce texte est trop long pour le modèle.").to_string())).boxed();
        }
        self.typed(REWRITE_TEXT_METHOD, encode(&call))
    }
    /// `harness_compact` (`compactionProtocol` 1) : le moteur résume l'historique d'une session
    /// ouverte au repos. `{taskId}` seul ; la réponse (`null`) ne porte aucun nombre de jetons et
    /// doit être vide. Ni le transcript ni les mesures ne se déduisent d'ici. L'appelant relit le
    /// journal (`AgentsStore::request_compaction`). Un identifiant hors forme ne part pas.
    pub fn compact(&self, call: TaskCall) -> HarnessFuture<()> {
        if !is_task_id(&call.task_id) {
            return futures::future::ready(Err(tr("Unknown session.", "Session inconnue.").to_string())).boxed();
        }
        self.call("harness_compact", encode(&call)).map(|result| {
            match result.map_err(super::bash::explain)? {
                Value::Null => Ok(()),
                _ => Err("harness_compact: invalid acknowledgement".to_owned()),
            }
        }).boxed()
    }

    /// Le harness garantit qu'aucun autre écrivain ne modifie le fil entre la lecture du sommet et
    /// l'édition. Aucun hôte réel ne le déclare (le contrat ne porte ni tour attendu ni verrou) :
    /// seul le double simulé exclusif le dit, et rien ne permet de le forcer sur un vrai hôte.
    pub fn turn_edit_exclusive(&self) -> bool {
        !self.0.is_real() && self.mock().is_some_and(|m| m.turn_edit_exclusive())
    }
    /// `harness_undo_turn`, lié au tour `expected` observé au sommet (jamais envoyé). Un tour
    /// inconnu (0) est refusé sans appel. Une erreur arrive après un effet possible : à relire.
    pub fn undo_turn(&self, task_id: &str, expected: u32) -> HarnessFuture<TurnEditReceipt> {
        self.turn_edit("harness_undo_turn", task_id, expected)
    }
    /// `harness_redo_turn`, lié au tour `expected` retiré par l'annulation (jamais envoyé).
    pub fn redo_turn(&self, task_id: &str, expected: u32) -> HarnessFuture<TurnEditReceipt> {
        self.turn_edit("harness_redo_turn", task_id, expected)
    }
    fn turn_edit(&self, method: &str, task_id: &str, expected: u32) -> HarnessFuture<TurnEditReceipt> {
        // Les paquets actuels ne prennent que taskId. Aucune exclusion vérifiable
        // ne protège le sommet sur un vrai hôte, même si le RPC est annoncé.
        if !self.turn_edit_exclusive() || !is_task_id(task_id) {
            return futures::future::ready(Err(tr(
                "This connection cannot lock the selected turn.",
                "Cette connexion ne permet pas de verrouiller le tour choisi.",
            ).to_owned())).boxed();
        }
        if expected == 0 {
            return futures::future::ready(Err(tr("Unknown turn: read the thread again.", "Tour inconnu : relis le fil.").to_string())).boxed();
        }
        self.typed::<TurnEditResult>(method, encode(&TurnEditCall { task_id: task_id.to_string() }))
            .map(move |r| r.map(|TurnEditResult { turn, prompt }| TurnEditReceipt { turn, prompt, matches: turn == expected }))
            .boxed()
    }
    /// `harness_answer` : tranche une carte ; un `cardClosed` suit.
    pub fn answer(&self, call: AnswerCall) -> HarnessFuture<()> {
        self.unit("harness_answer", encode(&call))
    }

    /// La note va au modèle. Aucune autre décision ni portée n'est possible ici.
    pub fn deny_with_note(&self, card_id: &str, note: String) -> HarnessFuture<()> {
        if !valid_denial_note(&note) {
            return futures::future::ready(Err(tr(
                "The denial reason must contain 1 to 2,000 characters.",
                "Le motif doit contenir de 1 à 2 000 caractères.",
            )
            .into()))
            .boxed();
        }
        let params = serde_json::json!({"cardId":card_id,"decision":"deny","scope":"once","note":note});
        // L'erreur du serveur peut citer la saisie.
        self.unit("harness_answer", params)
            .map(|r| r.map_err(|_| tr(
                "Denial unconfirmed. Try again if the request is still open.",
                "Refus non confirmé. Si la demande est toujours ouverte, réessaie.",
            ).into()))
            .boxed()
    }

    /// Lecture à la demande. Même une erreur de décodage ne doit pas montrer la charge brute.
    pub fn card_write_diff(&self, card_id: &str) -> HarnessFuture<Option<CardWriteDiff>> {
        #[derive(Deserialize)]
        struct Preview {
            #[serde(rename = "writeDiff")]
            diff: Option<CardWriteDiff>,
        }
        self.typed::<Preview>("harness_card_payload", serde_json::json!({"cardId":card_id}))
            .map(|r| match r {
                Ok(Preview { diff: Some(CardWriteDiff::Text { diff, .. }) }) if diff.len() > 64 * 1024 => {
                    Err(tr("The preview exceeds the engine’s size limit.", "L’aperçu dépasse la taille permise par le moteur.").into())
                }
                Ok(preview) => Ok(preview.diff),
                Err(_) => Err(tr("Could not read the proposed change.", "Impossible de lire la modification proposée.").into()),
            })
            .boxed()
    }

    /// `harness_plan_decide` sur la version `plan_id`. Seule une réponse `null` atteste la prise
    /// en compte, jamais le départ du tour suivant. L'erreur du serveur peut citer la note.
    pub fn plan_decide(&self, task_id: &str, plan_id: &str, decision: PlanDecision) -> HarnessFuture<()> {
        self.decide_plan(ProposedPlanDecisionCall::new(task_id, plan_id, decision))
    }

    pub fn decide_plan(&self, call: ProposedPlanDecisionCall) -> HarnessFuture<()> {
        self.call("harness_plan_decide", encode(&call))
            .map(|r| match r {
                Ok(Value::Null) => Ok(()),
                Ok(_) => Err(tr("unexpected answer", "réponse inattendue").into()),
                Err(error) => Err(error),
            })
            .boxed()
    }

    /// `harness_answer_question` : les choix ou le texte libre d'une demande interactive.
    pub fn answer_question(&self, call: AnswerQuestion) -> HarnessFuture<()> {
        self.unit("harness_answer_question", encode(&call))
    }
    rpc!(/// `harness_question_left` : la question qu'un arrêt a laissée sans réponse sur une session fermée.
        question_left(call: TaskCall) -> Option<QuestionRequest> = "harness_question_left");
    rpc!(/// `harness_interrupt` : `true` si quelque chose a été interrompu.
        interrupt(call: TaskCall) -> bool = "harness_interrupt");
    rpc!(/// `harness_stop` : le Stop de l'utilisateur ; un harness ancien répond « méthode inconnue ».
        stop(call: TaskCall) -> bool = "harness_stop");
    /// L'hôte doit vérifier les cinq champs au moment de l'arrêt. Sans repli sur `stop`.
    pub(crate) fn stop_observed(&self, call: inser_core::harness::ssh::StopTurn) -> HarnessFuture<bool> {
        self.typed("harness_stop_turn", encode(&call))
    }
    /// `harness_close` : arrête moteur et noyau, garde le worktree.
    pub fn close(&self, call: TaskCall) -> HarnessFuture<()> {
        self.unit("harness_close", encode(&call))
    }
    /// `harness_delete` : efface la tâche et tout ce qu'elle a laissé, sauf les copies rendues :
    /// elles contiennent un travail qui n'est nulle part ailleurs.
    pub fn delete(&self, call: impl Into<turn_history::DeleteSession>) -> HarnessFuture<Vec<turn_history::KeptCopy>> {
        self.call("harness_delete", encode(&call.into()))
            .map(|r| r.map_err(super::bash::explain).map(|answer| turn_history::kept_copies(&answer)))
            .boxed()
    }
    /// `harness_worktree_release_preview` (US21) : lecture seule de l'état de la copie gérée.
    /// Un identifiant hors forme ne part pas.
    pub fn worktree_release_preview(&self, call: release::ReleasePreviewCall) -> HarnessFuture<release::PreviewReply> {
        if !is_task_id(&call.task_id) {
            return futures::future::ready(Err(tr("Unknown session.", "Session inconnue.").to_string())).boxed();
        }
        self.typed(release::PREVIEW_METHOD, encode(&call))
    }

    /// Un aperçu Bash sans la génération d'origine ne permet pas de confirmer la copie.
    pub(crate) fn managed_release_preview(&self, check: super::managed::ManagedWorktreeCheck) -> HarnessFuture<release::PreviewReply> {
        if !check.valid() {
            return futures::future::ready(Err(super::managed::reason("unverified").to_string())).boxed();
        }
        self.typed(release::PREVIEW_METHOD, encode(&check))
    }

    /// `harness_worktree_release` (US21) : jamais `harness_delete`. Sans jeton d'aperçu, rien ne
    /// part. Toute erreur, réponse illisible comprise, laisse l'effet incertain : l'appelant relit
    /// l'aperçu avant un nouvel essai (`review::actions::release`).
    pub fn worktree_release(&self, call: release::ReleaseCall) -> HarnessFuture<release::ReleaseReply> {
        if !is_task_id(&call.task_id) || call.preview_token.trim().is_empty() {
            return futures::future::ready(Err(tr(
                "No preview attests this folder. Preview it again.",
                "Aucun aperçu n’atteste cette copie. Relance l’aperçu.",
            )
            .to_string()))
            .boxed();
        }
        self.typed(release::RELEASE_METHOD, encode(&call))
    }
    rpc!(/// `harness_fork_task`.
        fork_task(call: ForkCall) -> ForkView = "harness_fork_task");
    rpc!(/// `harness_apply_changes`.
        apply_changes(call: TaskCall) -> Applied = "harness_apply_changes");
    rpc!(/// `harness_restore_checkpoint`.
        restore_checkpoint(call: RestoreCall) -> CheckpointRestored = "harness_restore_checkpoint");
    rpc!(/// `harness_publish_changes`.
        publish_changes(call: PublishCall) -> Published = "harness_publish_changes");
    rpc!(/// `harness_rebase_task`.
        rebase_task(call: RebaseCall) -> Rebased = "harness_rebase_task");
    /// `harness_plan_assembly` / `propose`.
    pub fn plan_assembly_propose(&self, task_id: String, plan: String) -> HarnessFuture<PlanAssemblyProposalView> {
        self.typed("harness_plan_assembly", encode(&PlanAssemblyCall { task_id, action: PlanAssemblyAction::Propose { plan } }))
    }
    /// `harness_plan_assembly` / `materialize`.
    pub fn plan_assembly_materialize(&self, task_id: String, proposal: Value) -> HarnessFuture<AssemblyCheckpoint> {
        self.typed(
            "harness_plan_assembly",
            encode(&PlanAssemblyCall { task_id, action: PlanAssemblyAction::Materialize { proposal } }),
        )
    }
    /// `harness_plan_assembly` / `reconcile`.
    pub fn plan_assembly_reconcile(&self, task_id: String) -> HarnessFuture<AssemblyRecovery> {
        self.typed("harness_plan_assembly", encode(&PlanAssemblyCall { task_id, action: PlanAssemblyAction::Reconcile }))
    }
    rpc!(/// `harness_resume` : rouvre une tâche fermée avec un nouveau tour.
        resume(call: ResumeCall) -> TaskView = "harness_resume");
    rpc!(/// `harness_goal_set` : objectif, vérifications et limites ; jamais envoyé comme `/goal`.
        goal_set(call: GoalSet) -> GoalState = "harness_goal_set");
    rpc!(/// `harness_goal_get` : `None` sans objectif.
        goal_get(call: TaskCall) -> Option<GoalState> = "harness_goal_get");
    rpc!(/// `harness_goal_control`.
        goal_control(call: GoalControl) -> GoalState = "harness_goal_control");
    rpc!(/// `harness_journal`.
        journal(call: JournalCall) -> Vec<JournalEvent> = "harness_journal");
    /// `harness_folder_kind` : un dossier disparu est une réponse (`missing`).
    pub fn folder_kind(&self, folder: String) -> HarnessFuture<FolderKind> {
        self.typed("harness_folder_kind", serde_json::json!({ "folder": folder }))
    }
    rpc!(/// `harness_status`.
        harness_status() -> HarnessStatus = "harness_status");
    rpc!(/// `harness_kernels` : les tâches dont le processus Python tourne.
        kernels() -> Vec<String> = "harness_kernels");
    rpc!(/// `harness_session_folder` : le dossier d'une tâche sans projet, créé au besoin.
        session_folder(call: TaskCall) -> String = "harness_session_folder");

    pub(crate) fn verified_session_folder(&self, task_id: &str) -> HarnessFuture<VerifiedSessionFolder> {
        self.typed("harness_session_folder", serde_json::json!({"taskId": task_id, "verified": true}))
    }
    rpc!(/// `harness_transcript` : la conversation reconstruite depuis le journal.
        transcript(call: TaskCall) -> Vec<Entry> = "harness_transcript");
    rpc!(/// `harness_changes` : diff base → dernier checkpoint.
        changes(call: TaskCall) -> Changes = "harness_changes");
    rpc!(/// `harness_worktree_proof` vérifie la copie du Kernel local sans la rouvrir.
        worktree_proof(call: TaskCall) -> WorktreeProof = "harness_worktree_proof");
    rpc!(/// `harness_list_dir`.
        list_dir(call: TaskPathCall) -> TaskDir = "harness_list_dir");
    /// La découverte automatique s'arrête aux dépôts imbriqués. Ouvrir
    /// explicitement un dossier dans Fichiers reste une action distincte.
    pub fn list_dir_for_index(&self, call: TaskPathCall) -> HarnessFuture<TaskDir> {
        let mut params = encode(&call);
        params["forIndex"] = Value::Bool(true);
        self.typed("harness_list_dir", params)
    }

    rpc!(/// `harness_read_file`.
        read_file(call: TaskPathCall) -> TaskFile = "harness_read_file");
    rpc!(/// `harness_engines` : le registre des moteurs.
        engines() -> Vec<EngineDescriptor> = "harness_engines");
    rpc!(/// Les moteurs de la machine, pour les réglages sous Bash (le Kernel lancé à côté).
        machine_engines() -> Vec<EngineDescriptor> = "harness_machine_engines");
    rpc!(/// Le catalogue d'un moteur de la machine que Bash ne propose pas.
        machine_models(call: ModelsCall) -> Vec<ModelInfo> = "harness_machine_models");
    rpc!(/// `harness_models` : le catalogue d'un moteur, dans son ordre.
        models(call: ModelsCall) -> Vec<ModelInfo> = "harness_models");

    rpc!(/// `harness_engine_accounts`.
        engine_accounts(call: EngineCall) -> Vec<ListedAccount> = "harness_engine_accounts");
    rpc!(/// `harness_engine_account_add`.
        add_engine_account(call: AccountAddCall) -> EngineAccount = "harness_engine_account_add");
    rpc!(/// `harness_engine_account_rename`.
        rename_engine_account(call: AccountRenameCall) -> EngineAccount = "harness_engine_account_rename");
    /// `harness_engine_account_remove`.
    pub fn remove_engine_account(&self, call: AccountRemoveCall) -> HarnessFuture<()> {
        self.unit("harness_engine_account_remove", encode(&call))
    }
    rpc!(/// `harness_account`.
        account(call: AccountCall) -> AccountView = "harness_account");
    rpc!(/// `harness_login` : rendu une fois fini (connecté ou annulé).
        login(call: LoginCall) -> LoginEnd = "harness_login");
    rpc!(/// `harness_login_url` : le lien de la connexion en cours.
        login_url(call: ProviderCall) -> Option<String> = "harness_login_url");
    rpc!(/// `harness_login_device_code` : la page et le code de la connexion en cours.
        login_device_code(call: ProviderCall) -> Option<DeviceCode> = "harness_login_device_code");
    /// `harness_login_cancel`.
    pub fn login_cancel(&self, call: ProviderCall) -> HarnessFuture<()> {
        self.unit("harness_login_cancel", encode(&call))
    }
    /// `harness_logout`.
    pub fn logout(&self, call: ProviderCall) -> HarnessFuture<()> {
        self.unit("harness_logout", encode(&call))
    }

    rpc!(/// `harness_engine_maintenance`.
        engine_maintenance(call: MaintenanceCall) -> EngineMaintenance = "harness_engine_maintenance");
    /// `harness_engine_install` : rendu une fois fini.
    pub fn install_engine(&self, call: EngineCall) -> HarnessFuture<()> {
        self.unit("harness_engine_install", encode(&call))
    }
    /// `harness_install_cancel`.
    pub fn cancel_install(&self) -> HarnessFuture<()> {
        self.unit("harness_install_cancel", Value::Null)
    }
    rpc!(/// `harness_engine_update` : lance la mise à jour et rend aussitôt sa vue.
        update_engine(call: UpdateCall) -> EngineMaintenance = "harness_engine_update");

    rpc!(/// `harness_provider_instances`.
        provider_instances() -> Vec<InstanceView> = "harness_provider_instances");
    rpc!(/// `harness_provider_instance_add`.
        add_provider_instance(call: InstanceAdd) -> InstanceView = "harness_provider_instance_add");
    rpc!(/// `harness_provider_instance_update`.
        update_provider_instance(call: InstanceUpdate) -> InstanceView = "harness_provider_instance_update");
    /// `harness_provider_instance_remove`.
    pub fn remove_provider_instance(&self, call: InstanceRemoveCall) -> HarnessFuture<()> {
        self.unit("harness_provider_instance_remove", encode(&call))
    }
    rpc!(/// `harness_provider_endpoint_add`.
        add_provider_endpoint(call: EndpointAdd) -> InstanceView = "harness_provider_endpoint_add");

    rpc!(/// `harness_mcp_servers`.
        mcp_servers(call: McpServersCall) -> McpSettings = "harness_mcp_servers");
    /// `harness_mcp_add`.
    pub fn add_mcp_server(&self, call: McpAddCall) -> HarnessFuture<()> {
        self.unit("harness_mcp_add", encode(&call))
    }

    pub fn add_mcp_server_orcharness(&self, call: McpAddCall) -> HarnessFuture<()> {
        match call.orcharness_params() {
            Ok(params) => self.unit("harness_mcp_add", params),
            Err(error) => futures::future::ready(Err(error)).boxed(),
        }
    }
    /// `harness_mcp_remove`.
    pub fn remove_mcp_server(&self, call: McpNameCall) -> HarnessFuture<()> {
        self.unit("harness_mcp_remove", encode(&call))
    }
    /// `harness_mcp_enable`.
    pub fn enable_mcp_server(&self, call: McpEnableCall) -> HarnessFuture<()> {
        self.unit("harness_mcp_enable", encode(&call))
    }
    rpc!(/// `harness_mcp_probe`.
        probe_mcp_server(call: McpNameCall) -> McpProbe = "harness_mcp_probe");

    rpc!(/// `harness_engine_places`.
        engine_places() -> PlacesView = "harness_engine_places");
    rpc!(/// `harness_set_engine_limit`.
        set_engine_limit(call: EngineLimitCall) -> PlacesView = "harness_set_engine_limit");

    rpc!(/// `harness_budget_pool`.
        budget_pool(call: TaskCall) -> PoolView = "harness_budget_pool");
    rpc!(/// `harness_budget_set`.
        set_budget(call: BudgetSet) -> PoolView = "harness_budget_set");

    rpc!(/// `harness_trusted_projects`.
        trusted_projects() -> Vec<ProjectTrust> = "harness_trusted_projects");
    rpc!(/// `harness_project_trust`.
        project_trust(call: ProjectTrustCall) -> ProjectTrust = "harness_project_trust");
    rpc!(/// `harness_trust_project`.
        trust_project(call: TrustProjectCall) -> ProjectTrust = "harness_trust_project");
    rpc!(/// `harness_distrust_project` : `true` s'il y avait une session.
        distrust_project(call: DistrustProjectCall) -> bool = "harness_distrust_project");

    rpc!(/// `harness_flags`.
        flags() -> Vec<FlagView> = "harness_flags");
    rpc!(/// `harness_flag_set`.
        set_flag(call: FlagSet) -> Vec<FlagView> = "harness_flag_set");
    rpc!(/// `harness_flags_file_set` (propre à inser).
        set_flag_file(call: FlagSet) -> FlagFileWritten = "harness_flags_file_set");

    /// L'autorité des réglages et de la confiance est le Kernel, même sous Bash.
    pub fn settings_status(&self) -> HarnessFuture<HarnessStatus> {
        self.typed(inser_methods::TRUST_STATUS, Value::Null)
    }

    pub(crate) fn set_flag_file_at(&self, call: FlagSet, expected: &str) -> HarnessFuture<FlagFileWritten> {
        self.typed(inser_methods::FLAGS_FILE_SET, serde_json::json!({
            "name": call.name, "on": call.on, "expectedFile": expected,
        }))
    }

    rpc!(/// `harness_quota_fallbacks`.
        quota_fallbacks() -> QuotaFallbacks = "harness_quota_fallbacks");
    rpc!(/// `harness_quota_fallbacks_save`.
        save_quota_fallbacks(call: QuotaFallbacksSave) -> QuotaFallbacks = "harness_quota_fallbacks_save");
    rpc!(/// `harness_schedules`.
        schedules() -> Schedules = "harness_schedules");
    rpc!(/// `harness_schedules_save`.
        save_schedules(call: SchedulesSave) -> Schedules = "harness_schedules_save");
    rpc!(/// `harness_secret_identities`.
        secret_identities() -> SecretIdentities = "harness_secret_identities");
    rpc!(/// `harness_secret_identities_save`.
        save_secret_identities(call: SecretIdentitiesSave) -> SecretIdentities = "harness_secret_identities_save");
    rpc!(/// `harness_secret_value_set` : la valeur ne fait que traverser.
        set_secret_value(call: SecretValueSet) -> SecretIdentities = "harness_secret_value_set");
    rpc!(/// `harness_secret_value_remove`.
        remove_secret_value(call: SecretValueRemoveCall) -> SecretIdentities = "harness_secret_value_remove");

    rpc!(/// `harness_usage_summary`.
        usage_summary(call: UsageSummaryCall) -> UsageSummary = "harness_usage_summary");
    rpc!(/// `harness_activity`.
        activity(call: ActivityCall) -> Vec<ProviderActivity> = "harness_activity");
    rpc!(/// `local_activity` (propre à inser) : historiques locaux de Codex et Claude Code.
        local_activity(call: LocalActivityCall) -> LocalActivity = "local_activity");
    rpc!(/// Profil Bash contrôlé par Inser, sans lecture des historiques CLI.
        bash_activity(call: LocalActivityCall) -> LocalActivity = "bash_activity");

    rpc!(/// `harness_opencode_settings`.
        opencode_settings() -> OpenCodeSettingsView = "harness_opencode_settings");
    rpc!(/// `harness_opencode_settings_save`.
        save_opencode_settings(call: OpenCodeSettingsSave) -> OpenCodeSettingsView = "harness_opencode_settings_save");

    rpc!(/// `harness_diagnose` (propre à inser) : paquet et daemon, sans rien relancer.
        diagnose() -> HarnessDiagnosis = "harness_diagnose");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_id_form() {
        assert!(is_task_id("desk-1795940000000-aaaaaa"));
        assert!(is_task_id("desk-abc"));
        assert!(!is_task_id("desk-ab"));
        assert!(!is_task_id("task-1795940000000"));
        assert!(!is_task_id("desk-a b c"));
        assert_eq!(new_task_id(1795940000000, 0.0), "desk-1795940000000-000000");
        assert!(is_task_id(&new_task_id(1795940000000, 0.999)));
    }

    #[test]
    fn inser_events_are_read() {
        assert_eq!(HarnessEvent::from_value(serde_json::json!({"type":"harnessLost"})), Some(HarnessEvent::Lost));
        let u = HarnessEvent::from_value(serde_json::json!({"type":"cardClosed","taskId":"desk-abc","cardId":"card-1"}));
        assert_eq!(
            u,
            Some(HarnessEvent::Update(Update::CardClosed { task_id: "desk-abc".into(), card_id: "card-1".into() }))
        );
    }

    /// Le guidage : forme exacte `{taskId, expectedTurn, text}`, six statuts lus, tout autre refusé,
    /// texte borné en octets UTF-8 avant tout appel.
    #[test]
    fn guidage_encode_le_tour_attendu_et_lit_les_six_reponses() {
        let call = SteerTurn { task_id: "desk-abc".into(), expected_turn: 7, text: "garde l’API publique".into(), origin: None };
        assert_eq!(encode(&call), serde_json::json!({"taskId":"desk-abc","expectedTurn":7,"text":"garde l’API publique"}));
        for (raw, status) in [
            ("steered", SteerStatus::Steered),
            ("unsupported", SteerStatus::Unsupported),
            ("unavailable", SteerStatus::Unavailable),
            ("busy", SteerStatus::Busy),
            ("rejected", SteerStatus::Rejected),
            ("uncertain", SteerStatus::Uncertain),
        ] {
            assert_eq!(decode::<SteerResult>(serde_json::json!({"status": raw})).unwrap().status, status);
        }
        assert!(decode::<SteerResult>(serde_json::json!({"status": "queued"})).is_err());
        assert!(decode::<SteerResult>(serde_json::json!({})).is_err());
        // 16 384 octets accentués passent, un de plus non ; blanc et caractère nul refusés.
        let accents = "é".repeat(STEER_TEXT_MAX / 2);
        assert_eq!(accents.len(), STEER_TEXT_MAX);
        assert_eq!(steer_text_refusal(&accents), None);
        assert!(steer_text_refusal(&format!("{accents}a")).is_some_and(|r| r.contains("16385")));
        assert!(steer_text_refusal(" \n\t").is_some());
        assert!(steer_text_refusal("a\0b").is_some());
        assert_eq!(steer_text_refusal("a"), None);
    }

    #[test]
    fn bash_fichiers_index_seul_et_refus_du_dossier_sans_repli() {
        use super::super::mock::{MockHarness, MockOptions};
        use serde_json::json;
        let mock = MockHarness::new(MockOptions::instant());
        let client = HarnessClient::new(mock.clone());
        mock.set_override("harness_list_dir", Some(Arc::new(|params, _| Box::pin(async move {
            Ok(json!({"path":params["path"], "entries":[], "truncated":false}))
        }))));
        let call = TaskPathCall { task_id: "bash-abc".into(), path: "src".into() };
        assert_eq!(MockHarness::block_on(client.list_dir(call.clone())).unwrap().path, "src");
        assert_eq!(MockHarness::block_on(client.list_dir_for_index(call.clone())).unwrap().path, "src");
        assert_eq!(mock.calls_to("harness_list_dir"), [
            json!({"taskId":"bash-abc", "path":"src"}),
            json!({"taskId":"bash-abc", "path":"src", "forIndex":true}),
        ]);
        mock.set_override("harness_read_file", Some(Arc::new(|_, _| Box::pin(async {
            Err("The original Bash session folder could not be verified. Start a new session to browse files.".into())
        }))));
        let error = MockHarness::block_on(client.read_file(TaskPathCall { path: "src/lib.rs".into(), ..call })).unwrap_err();
        assert!(error.contains("Start a new session"));
        assert_eq!(mock.calls_to("harness_read_file"), [json!({"taskId":"bash-abc", "path":"src/lib.rs"})]);
    }

    #[test]
    fn guidage_refuse_sans_appel_un_texte_hors_contrat() {
        let mock = super::super::mock::MockHarness::new(super::super::mock::MockOptions::instant());
        let client = HarnessClient::new(mock.clone());
        for (text, turn) in [("x".repeat(STEER_TEXT_MAX + 1), 7), ("".into(), 7), ("ok".into(), 0)] {
            let call = SteerTurn { task_id: "desk-abc".into(), expected_turn: turn, text, origin: None };
            assert!(super::super::mock::MockHarness::block_on(client.steer(call)).is_err());
        }
        assert!(mock.calls_to("harness_steer").is_empty());
    }

    /// T014 · La réduction : `{taskId}` seul, une réponse vide vaut accord sans aucun nombre de
    /// jetons, un refus reste un `Err` ; un identifiant hors forme ne part pas.
    #[test]
    fn reduction_envoie_la_tache_seule_et_lit_une_reponse_vide() {
        use super::super::mock::{MockHarness, MockOptions};
        let mock = MockHarness::new(MockOptions::instant());
        let client = HarnessClient::new(mock.clone());
        for reply in [Value::Null, serde_json::json!({}), serde_json::json!({"freedTokens": 500})] {
            let valid = reply.is_null();
            mock.set_override("harness_compact", Some(Arc::new(move |_, _| {
                let reply = reply.clone();
                Box::pin(async move { Ok(reply) })
            })));
            assert_eq!(MockHarness::block_on(client.compact(TaskCall::new("desk-abc"))).is_ok(), valid);
        }
        assert_eq!(mock.calls_to("harness_compact"), vec![serde_json::json!({"taskId":"desk-abc"}); 3]);
        mock.set_override("harness_compact", Some(Arc::new(|_, _| Box::pin(async { Err("session occupée".to_string()) }))));
        assert!(MockHarness::block_on(client.compact(TaskCall::new("desk-abc"))).is_err());
        mock.clear_calls();
        assert!(MockHarness::block_on(client.compact(TaskCall::new("pas-une-tache"))).is_err());
        assert!(mock.calls_to("harness_compact").is_empty());
    }

    /// US05 : `{taskId}` seul sur le fil, réponse `{turn, prompt}` rapprochée du tour observé,
    /// tour inconnu refusé sans appel, exclusivité propre au double exclusif.
    #[test]
    fn edition_du_tour_client_interdit_un_appel_sans_exclusivite() {
        use super::super::mock::{MockHarness, MockOptions, MockTurnEdit};
        let mock=MockHarness::new(MockOptions::instant());
        let client=HarnessClient::new(mock.clone());
        mock.set_turn_edit(Some(MockTurnEdit {exclusive:false,..Default::default()}));
        assert!(MockHarness::block_on(client.undo_turn("desk-abc",3)).is_err());
        assert!(MockHarness::block_on(client.redo_turn("desk-abc",3)).is_err());
        assert!(mock.calls_to("harness_undo_turn").is_empty() && mock.calls_to("harness_redo_turn").is_empty());
    }

    #[test]
    fn edition_du_tour_envoie_la_tache_seule_et_lie_le_tour_observe() {
        use super::super::mock::{MockHarness, MockOptions, MockTurnEdit};
        assert_eq!(encode(&TurnEditCall { task_id: "desk-abc".into() }), serde_json::json!({"taskId":"desk-abc"}));
        assert!(decode::<TurnEditResult>(serde_json::json!({"turn":3})).is_err());
        let mock = MockHarness::new(MockOptions::instant());
        let client = HarnessClient::new(mock.clone());
        assert!(!client.turn_edit_exclusive());
        assert!(MockHarness::block_on(client.undo_turn("desk-abc", 0)).is_err());
        assert!(MockHarness::block_on(client.redo_turn("desk-abc", 0)).is_err());
        assert!(mock.calls_to("harness_undo_turn").is_empty() && mock.calls_to("harness_redo_turn").is_empty());
        mock.set_turn_edit(Some(MockTurnEdit::default()));
        mock.set_override("harness_undo_turn", Some(Arc::new(|_, _| Box::pin(async { Ok(serde_json::json!({"turn":2,"prompt":"Deux"})) }))));
        let receipt = MockHarness::block_on(client.undo_turn("desk-abc", 3)).unwrap();
        assert_eq!(receipt, TurnEditReceipt { turn: 2, prompt: "Deux".into(), matches: false });
        assert_eq!(mock.calls_to("harness_undo_turn"), [serde_json::json!({"taskId":"desk-abc"})]);
        mock.set_turn_edit(Some(MockTurnEdit { exclusive: false, ..Default::default() }));
        assert!(!client.turn_edit_exclusive());
        mock.set_turn_edit(Some(MockTurnEdit::default()));
        assert!(client.turn_edit_exclusive());
    }

    #[test]
    fn unknown_method_matches_rpc_refusal() {
        assert!(unknown_method("méthode inconnue : harness_stop", "harness_stop"));
        assert!(unknown_method("unknown method", "harness_stop"));
        assert!(unknown_method("unknown method: harness_stop", "harness_stop"));
        assert!(!unknown_method("unknown method: harness_stop_extra", "harness_stop"));
        assert!(!unknown_method("autre", "harness_stop"));
    }

    #[test]
    fn orcharness_lit_les_questions_et_le_snapshot_des_anciens_harness() {
        let question = serde_json::json!({
            "id": "q-123", "taskId": "desk-abc", "turn": 1,
            "questions": [{"id":"0", "header":"Tests", "question":"Quels tests ?", "multiSelect":true,
                "options":[{"label":"Unitaires","description":""},{"label":"Intégration","description":"Le parcours"}]}]
        });
        let event = HarnessEvent::from_value(serde_json::json!({"type":"question", "question":question}));
        let Some(HarnessEvent::Update(Update::Question { question: request })) = event else { panic!("question attendue") };
        assert!(request.questions[0].multi_select);
        assert_eq!(request.questions[0].options[1].description, "Le parcours");
        let snapshot: Snapshot = decode(serde_json::json!({"tasks":[], "cards":[], "questions":[question]})).unwrap();
        assert_eq!(snapshot.questions, [request]);
        assert!(decode::<Snapshot>(serde_json::json!({"tasks":[], "cards":[]})).unwrap().questions.is_empty());
        assert_eq!(
            HarnessEvent::from_value(serde_json::json!({"type":"questionClosed","taskId":"desk-abc","questionId":"q-123"})),
            Some(HarnessEvent::Update(Update::QuestionClosed { task_id: "desk-abc".into(), question_id: "q-123".into() }))
        );
    }

    #[test]
    fn orcharness_ne_perd_pas_les_entrees_qui_contiennent_un_plan() {
        let event = HarnessEvent::from_value(serde_json::json!({
            "type":"entries", "taskId":"desk-abc", "seq":5,
            "entries":[{"v":1, "seq":5, "tsMs":1, "role":"assistant", "content":[{"type":"plan","text":"# Ma proposition"}]}]
        }));
        let Some(HarnessEvent::Update(Update::Entries { entries, .. })) = event else { panic!("plan attendu") };
        assert!(crate::derive::ends_delta(&entries));
        assert!(crate::search::thread_text(Some(&entries)).contains("Ma proposition"));
    }

    #[test]
    fn orcharness_reconnait_le_programme_du_harness_avant_et_apres_le_renommage() {
        for name in ["termorcharness", "orcharness"] {
            assert_eq!(decode::<ProgramSource>(serde_json::json!(name)).unwrap(), ProgramSource::Termorcharness);
            assert_eq!(decode::<Afterwards>(serde_json::json!(format!("{name}_copy"))).unwrap(), Afterwards::TermorcharnessCopy);
            let owner = decode::<Owner>(serde_json::json!({"kind":name, "path":"bin"})).unwrap();
            assert_eq!(owner, Owner::Termorcharness { path: "bin".into() });
        }
    }

    /// Une réponse complète de `harness_engine_maintenance` avec les trois valeurs au nom donné.
    fn maintenance_named(source: &str, afterwards: &str, owner: &str) -> Value {
        let mut program = encode(&super::super::mock::fixtures::program_fixtures()["codex"]);
        program["source"] = source.into();
        program["update"]["target"]["afterwards"] = afterwards.into();
        program["update"]["owner"] = serde_json::json!({"kind": owner, "path": "C:/bin/codex.exe"});
        program
    }

    #[test]
    fn orcharness_lit_la_maintenance_des_deux_protocoles_et_refuse_une_valeur_inconnue() {
        // Protocole 2 et protocole 4 : la même vue.
        let old: EngineMaintenance = decode(maintenance_named("termorcharness", "termorcharness_copy", "termorcharness")).unwrap();
        let new: EngineMaintenance = decode(maintenance_named("orcharness", "orcharness_copy", "orcharness")).unwrap();
        assert_eq!(old, new);
        assert_eq!(new.source, ProgramSource::Termorcharness);
        let update = new.update.as_ref().unwrap();
        assert_eq!((update.target.afterwards, &update.owner), (Afterwards::TermorcharnessCopy, &Owner::Termorcharness { path: "C:/bin/codex.exe".into() }));
        // Ni l'un ni l'autre : une erreur lisible qui cite la valeur, jamais un défaut silencieux.
        let readable = |e: String| {
            assert!(e.starts_with("Could not read the harness response: "), "{e}");
            assert!(e.contains("`autre`"), "{e}");
        };
        readable(decode::<ProgramSource>(serde_json::json!("autre")).unwrap_err());
        readable(decode::<Afterwards>(serde_json::json!("autre")).unwrap_err());
        readable(decode::<Owner>(serde_json::json!({"kind":"autre", "path":"bin"})).unwrap_err());
        for broken in [
            maintenance_named("autre", "orcharness_copy", "orcharness"),
            maintenance_named("orcharness", "autre", "orcharness"),
            maintenance_named("orcharness", "orcharness_copy", "autre"),
            // Le suffixe seul ne suffit pas.
            maintenance_named("orcharness", "autre_copy", "orcharness"),
        ] {
            let e = decode::<EngineMaintenance>(broken).unwrap_err();
            assert!(e.starts_with("Could not read the harness response: ") && e.contains("autre"), "{e}");
        }
    }

    #[test]
    fn orcharness_n_ecrit_ni_la_source_ni_la_suite_ni_le_proprietaire() {
        // Les appels de maintenance ne portent que le moteur et la confirmation.
        let calls = [
            encode(&MaintenanceCall { engine: "codex".into(), refresh: None }),
            encode(&UpdateCall { engine: "codex".into(), confirmed: true }),
            encode(&EngineCall { engine: "codex".into() }),
        ];
        for call in calls {
            let text = call.to_string();
            assert!(!text.contains("charness") && !text.contains("source") && !text.contains("afterwards") && !text.contains("kind"), "{text}");
        }
    }

    #[test]
    fn decision_de_plan_deux_variantes_exclusives_sans_cle_de_plus() {
        let id = format!("plan-{}", "0a".repeat(32));
        let approve = encode(&ProposedPlanDecisionCall::new("desk-abc", &id, PlanDecision::Approve));
        assert_eq!(approve, serde_json::json!({"taskId":"desk-abc","planId":id,"decision":"approve","mode":"auto"}));
        let note = PlanNote::parse("préserve la migration").unwrap();
        let revise = encode(&ProposedPlanDecisionCall::new("desk-abc", &id, PlanDecision::KeepPlanning { note }));
        assert_eq!(revise, serde_json::json!({"taskId":"desk-abc","planId":id,"decision":"keep_planning","note":"préserve la migration"}));
        let bare = encode(&ProposedPlanDecisionCall::new("desk-abc", &id, PlanDecision::KeepPlanning { note: None }));
        assert_eq!(bare, serde_json::json!({"taskId":"desk-abc","planId":id,"decision":"keep_planning"}));
        // La forme lue : chaque mélange et chaque clé de plus sont refusés.
        let read = |v: Value| decode::<ProposedPlanDecisionCall>(v).and_then(|c| c.check());
        assert_eq!(read(approve.clone()), Ok(PlanDecision::Approve));
        assert!(read(revise).is_ok() && read(bare).is_ok());
        for broken in [
            serde_json::json!({"taskId":"desk-abc","planId":id,"decision":"approve"}),
            serde_json::json!({"taskId":"desk-abc","planId":id,"decision":"approve","mode":"auto","note":"x"}),
            serde_json::json!({"taskId":"desk-abc","planId":id,"decision":"keep_planning","mode":"auto"}),
            serde_json::json!({"taskId":"desk-abc","planId":id,"decision":"approve","mode":"full"}),
            serde_json::json!({"taskId":"desk-abc","planId":id,"decision":"keep_planning","note":"a\u{0}b"}),
            serde_json::json!({"taskId":"desk-abc","planId":id,"decision":"keep_planning","note":"   "}),
            serde_json::json!({"taskId":"desk-abc","planId":"plan-1","decision":"keep_planning"}),
            serde_json::json!({"taskId":"desk-abc","planId":id,"decision":"keep_planning","expectedTurn":2}),
        ] {
            assert!(read(broken.clone()).is_err(), "{broken}");
        }
        // 4 096 octets UTF-8 au plus, comptés en octets et non en caractères.
        assert!(PlanNote::parse(&"é".repeat(2048)).unwrap().is_some());
        assert!(PlanNote::parse(&format!("{}a", "é".repeat(2048))).is_err());
        assert!(PlanNote::parse(&"a".repeat(PLAN_NOTE_LIMIT)).is_ok());
        assert!(PlanNote::parse("\0").is_err());
        assert_eq!(PlanNote::parse(" \n "), Ok(None));
    }

    #[test]
    fn plan_propose_lu_du_journal() {
        let id = format!("plan-{}", "b".repeat(64));
        let event = |turn: Option<i64>, payload: Value| JournalEvent {
            seq: 9, ts_ms: 1, task_id: "desk-abc".into(), turn, kind: "plan.proposed".into(),
            payload: payload.as_object().cloned().unwrap_or_default(),
        };
        let ok = event(Some(2), serde_json::json!({"planId":id,"text":"# Plan","engine":"codex","revision":"c0ffee","extra":1}));
        let plan = ProposedPlan::from_event(&ok).expect("lisible");
        assert_eq!((plan.turn, plan.seq, plan.plan_id.as_str(), plan.revision.as_str()), (2, 9, id.as_str(), "c0ffee"));
        assert!(ProposedPlan::from_event(&event(None, serde_json::json!({"planId":id,"text":"x","engine":"codex","revision":"r"}))).is_none());
        assert!(ProposedPlan::from_event(&event(Some(2), serde_json::json!({"truncated":"{\"planId\""}))).is_none());
        let mut other = ok.clone();
        other.kind = "engine.plan".into();
        assert!(ProposedPlan::from_event(&other).is_none());
    }

    #[test]
    fn orcharness_mcp_lit_une_liste_non_vide_et_ecrit_les_deux_formats() {
        let server: McpServerView = decode(serde_json::json!({
            "name":"demo", "source":"user", "target":"srv", "transport":"stdio",
            "disabled":false, "status":{"status":"pending"}
        })).unwrap();
        assert!(!server.network);
        let call = McpAddCall {
            name: "demo".into(),
            config: McpServerConfig {
                command: Some("srv".into()),
                args: Some(vec!["un argument".into()]),
                env: Some([("CLE".into(), "{env:NOM}".into())].into()),
                termorcharness: Some(McpTermorcharness { network: Some(true) }),
                ..Default::default()
            },
        };
        assert_eq!(encode(&call)["config"]["termorcharness"]["network"], true);
        assert_eq!(call.orcharness_params().unwrap(), serde_json::json!({
            "name":"demo", "config":{"type":"local","command":["srv","un argument"],"environment":{"CLE":"{env:NOM}"}}
        }));
        for transport in ["http", "sse"] {
            let call = McpAddCall {
                name: "distant".into(),
                config: McpServerConfig {
                    kind: Some(transport.into()), url: Some("https://example.invalid".into()),
                    headers: Some([("Exemple".into(), "{env:NOM}".into())].into()),
                    ..Default::default()
                },
            };
            assert_eq!(call.orcharness_params().unwrap(), serde_json::json!({
                "name":"distant", "config":{"type":"remote","url":"https://example.invalid","transport":transport,"headers":{"Exemple":"{env:NOM}"}}
            }));
        }
    }
}
