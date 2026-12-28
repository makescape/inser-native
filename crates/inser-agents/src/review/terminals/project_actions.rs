//! US20 · Actions de projet, côté logique : accords locaux, registre durable des exécutions par
//! copie, portes des dépendances, idempotence des déclenchements et reprise après fermeture.
//!
//! - **Accord** : lié au projet (identité canonique locale), à l'action, à son rôle, à son
//!   déclencheur, à son dossier relatif et à l'empreinte exacte de sa définition. Il vit dans le
//!   stockage d'Inser (`<données>/agents/`), jamais dans le dépôt, et ne sert qu'au projet qui
//!   l'a reçu. Sans accord valide, la définition se lit, rien ne part.
//! - **Journal** : chaque départ est écrit sur le disque (`Storage::guard` puis `set_durable`)
//!   avant tout lancement. Un départ dont l'issue est inconnue (fermeture, panne) passe « à
//!   vérifier » et bloque toute nouvelle tentative de cette action dans cette copie jusqu'à ce
//!   que l'utilisateur la tranche. Rien ne redémarre à l'aveugle.
//! - **Déclenchement** : un événement automatique (création, fermeture) ne lance qu'une fois
//!   chaque action par copie, même répété ; un départ manuel a sa propre clé.
//! - **Dépendances** : une étape ne part que si la dernière exécution de chacune de ses
//!   dépendances, dans la même copie, a réussi avec la définition actuelle.
//! - **Copie** : jamais le dossier principal à la place d'un worktree incertain.
//!
//! Les effets passent par [`ActionHost`] : l'hôte réel (raccord `inser-core`
//! `backend::project_actions`) revérifie la définition juste avant le départ, lance sans shell et
//! n'arrête que ses propres enfants. Sans hôte inscrit, la fonction se déclare indisponible.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use futures::StreamExt;
use futures::channel::mpsc;
use futures::future::LocalBoxFuture;
use gpui_kit::{App, AppContext, Context, Entity, Global, Task};
use serde::{Deserialize, Serialize};

use crate::harness::JournalEvent;
use crate::persist::{Storage, storage};
use crate::review::folder::{flag_field, text_field};

pub const LEDGER_VERSION: u32 = 1;
/// Octets de sortie gardés par exécution dans le journal (les derniers, déjà expurgés).
pub const OUTPUT_KEEP: usize = 16 * 1024;
/// Octets de sortie gardés à l'écran pendant une exécution.
pub const LIVE_KEEP: usize = 32 * 1024;
/// Exécutions terminées gardées par action et par copie.
pub const HISTORY_PER_ACTION: usize = 10;
/// Événements automatiques déjà traités gardés pour l'idempotence.
pub const HANDLED_KEEP: usize = 1024;
/// Au-delà de la durée maximale d'un nettoyage : la grâce d'arrêt d'`inser-core` (3 s) et une
/// marge.
pub const CLEANUP_GRACE_MS: u64 = 5_000;
/// U53-E02 · Pauses entre les relectures du `task.created` d'une session tout juste créée (le
/// Kernel répond à `harness_start` avant de l'écrire : 180 à 290 ms mesurés). U53-E03 : leur somme
/// (4,75 s) laisse à la dernière lecture une part de l'échéance [`CREATED_WAIT_MS`].
pub const CREATED_RETRY_MS: [u64; 7] = [250, 500, 500, 750, 1000, 1000, 750];
/// U53-E03 · Échéance unique de l'attente du `task.created`, lectures du journal comprises : une
/// lecture sans réponse ne la prolonge pas.
pub const CREATED_WAIT_MS: u64 = 5_000;

/// Clé de l'événement de fermeture d'une copie : stable, un nouvel essai de libération ne relance
/// pas un nettoyage déjà traité.
pub fn close_event_key(task_id: &str) -> String {
    format!("{task_id}:close")
}

/// Clé de l'événement de création d'une copie : stable, une relecture ou un nouveau signal de la
/// même création ne relance rien.
pub fn created_event_key(task_id: &str) -> String {
    format!("{task_id}:created")
}

// --- Définition vue par la logique ------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepKind {
    Setup,
    Run,
    Test,
    Cleanup,
}

impl StepKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Setup => tr("Setup", "Préparation"),
            Self::Run => tr("Run", "Lancement"),
            Self::Test => tr("Test", "Tests"),
            Self::Cleanup => tr("Cleanup", "Nettoyage"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepTrigger {
    Manual,
    Create,
    Close,
}

impl StepTrigger {
    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => tr("Manual", "Manuel"),
            Self::Create => tr("When the copy is created", "À la création de la copie"),
            Self::Close => tr("When the copy is closed", "À la fermeture de la copie"),
        }
    }
}

/// Une action telle que lue dans la copie (`inser-core` `ActionDef` et son empreinte).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionSpec {
    pub id: String,
    pub label: String,
    pub kind: StepKind,
    pub trigger: StepTrigger,
    pub depends_on: Vec<String>,
    pub fingerprint: String,
    /// Programme puis arguments, exactement comme ils partiront.
    pub command: Vec<String>,
    pub cwd: String,
    pub timeout_secs: u64,
}

// --- Journal durable --------------------------------------------------------------------------

/// Un accord : valable pour ce projet, cette action, ce rôle, ce déclencheur, ce dossier et
/// cette empreinte exacte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    pub action_id: String,
    pub kind: StepKind,
    pub trigger: StepTrigger,
    pub cwd: String,
    pub fingerprint: String,
    pub approved_ms: i64,
}

impl Approval {
    fn covers(&self, spec: &ActionSpec) -> bool {
        self.action_id == spec.id && self.kind == spec.kind && self.trigger == spec.trigger && self.cwd == spec.cwd && self.fingerprint == spec.fingerprint
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunState {
    /// Départ journalisé, lancement pas encore confirmé.
    Starting,
    Running,
    /// Retrouvé vivant après réouverture (même PID, même date de départ), sans poignée.
    Found,
    Succeeded,
    Failed,
    TimedOut,
    Stopped,
    /// Refusé avant tout départ (définition changée, dossier ou programme introuvable).
    Refused,
    /// Issue inconnue : à vérifier avant toute nouvelle tentative.
    ToVerify,
    /// Tranché par l'utilisateur après vérification.
    Abandoned,
}

impl RunState {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Found)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Starting => tr("Starting", "Démarrage"),
            Self::Running => tr("Running", "En cours"),
            Self::Found => tr("Still running (found after reopening)", "Toujours en cours (retrouvé à la réouverture)"),
            Self::Succeeded => tr("Succeeded", "Réussi"),
            Self::Failed => tr("Failed", "Échec"),
            Self::TimedOut => tr("Time limit reached", "Durée maximale atteinte"),
            Self::Stopped => tr("Stopped", "Arrêté"),
            Self::Refused => tr("Not started", "Non lancé"),
            Self::ToVerify => tr("To verify", "À vérifier"),
            Self::Abandoned => tr("Verified by you", "Vérifié par toi"),
        }
    }
}

/// Une exécution : une copie, une action, un déclenchement, une tentative, un propriétaire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRecord {
    pub run_id: String,
    pub copy: String,
    pub action_id: String,
    pub kind: StepKind,
    pub fingerprint: String,
    pub trigger: StepTrigger,
    pub event: String,
    pub attempt: u32,
    pub state: RunState,
    /// L'instance d'Inser qui détient le processus.
    pub owner: String,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub marker: Option<i64>,
    pub started_ms: i64,
    #[serde(default)]
    pub ended_ms: Option<i64>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub code: Option<i32>,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub note: Option<String>,
}

/// Le journal d'un projet, hors du dépôt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerFile {
    pub version: u32,
    pub project: String,
    pub approvals: Vec<Approval>,
    pub runs: Vec<RunRecord>,
    /// `copie|action|déclencheur|clé` des événements automatiques déjà traités.
    pub handled: Vec<String>,
    pub seq: u64,
}

impl LedgerFile {
    fn empty(project: &str) -> Self {
        Self { version: LEDGER_VERSION, project: project.into(), approvals: vec![], runs: vec![], handled: vec![], seq: 0 }
    }
}

/// Un déclenchement : manuel (clé unique par geste) ou automatique (clé de l'événement).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TriggerEvent {
    pub trigger: StepTrigger,
    pub key: String,
}

impl TriggerEvent {
    pub fn manual(key: impl Into<String>) -> Self {
        Self { trigger: StepTrigger::Manual, key: key.into() }
    }
    pub fn created(key: impl Into<String>) -> Self {
        Self { trigger: StepTrigger::Create, key: key.into() }
    }
    pub fn closed(key: impl Into<String>) -> Self {
        Self { trigger: StepTrigger::Close, key: key.into() }
    }
}

fn handled_key(copy: &str, action: &str, event: &TriggerEvent) -> String {
    format!("{copy}|{action}|{:?}|{}", event.trigger, event.key)
}

/// Pourquoi une dépendance retient une étape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepReason {
    Missing,
    NeverRan,
    Running,
    Failed,
    Changed,
}

/// Pourquoi une étape ne part pas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocked {
    Unavailable(String),
    UnknownAction,
    NeedsApproval,
    /// Un accord existe, pour une autre version : relecture requise.
    DefinitionChanged,
    WrongTrigger,
    AlreadyHandled { run_id: Option<String> },
    AlreadyRunning { run_id: String },
    NeedsVerification { run_id: String },
    Dependency { id: String, reason: DepReason },
    Storage(String),
    /// US53 · Clic sur une ligne qui dit « aucune tentative enregistrée » alors que le journal lu
    /// sur le disque montre déjà l'exécution `run_id`, enregistrée par une autre instance (partie ou
    /// refusée) : rien ne part sur ce clic.
    StartedElsewhere { run_id: String },
}

impl Blocked {
    pub fn message(&self) -> String {
        match self {
            Self::Unavailable(e) | Self::Storage(e) => e.clone(),
            Self::UnknownAction => tr("This action is no longer defined.", "Cette action n’est plus définie.").into(),
            Self::NeedsApproval => tr("Review and approve this exact definition first.", "Relis cette définition et approuve-la avant de lancer l’action.").into(),
            Self::DefinitionChanged => tr(
                "The definition changed since your approval. Review it again.",
                "La définition a changé depuis ton accord. Relis-la.",
            )
            .into(),
            Self::WrongTrigger => tr("This action is not set for this event.", "Cette action n’est pas prévue pour cet événement.").into(),
            Self::StartedElsewhere { .. } => tr(
                "Another Inser window already recorded an attempt. Nothing was started now. Click Run again to start it anyway.",
                "Une autre fenêtre d’Inser a déjà enregistré une tentative. Rien n’est parti maintenant. Un nouveau clic sur Lancer la lance quand même.",
            )
            .into(),
            Self::AlreadyHandled { .. } => tr("Already handled for this copy.", "Déjà traité pour cette copie.").into(),
            Self::AlreadyRunning { .. } => tr("Already running in this copy.", "Déjà en cours dans cette copie.").into(),
            Self::NeedsVerification { .. } => tr(
                "A previous run has an unknown result. Check it, then mark it as verified.",
                "Le résultat d’une exécution précédente est inconnu. Contrôle cette exécution puis marque-la comme vérifiée.",
            )
            .into(),
            Self::Dependency { id, reason } => match reason {
                DepReason::Missing => tr_format!("Waiting for “{id}”, which is no longer defined.", "En attente de « {id} », qui n’est plus définie."),
                DepReason::NeverRan => tr_format!("Waiting for “{id}” to succeed in this copy.", "En attente de la réussite de « {id} » dans cette copie."),
                DepReason::Running => tr_format!("Waiting for “{id}”, still running.", "En attente de « {id} », encore en cours."),
                DepReason::Failed => tr_format!("Blocked: “{id}” did not succeed. Retry it first.", "« {id} » a échoué. Relance-la d’abord."),
                DepReason::Changed => tr_format!(
                    "Blocked: “{id}” changed since its last success. Run it again first.",
                    "« {id} » a changé depuis sa dernière réussite. Relance-la d’abord."
                ),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalState {
    Approved,
    Missing,
    Changed,
}

/// Fin d'une exécution, rapportée par l'hôte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finish {
    pub state: RunState,
    pub code: Option<i32>,
    pub duration_ms: u64,
    pub output: String,
    pub truncated: bool,
}

/// Fin d'une exécution côté `inser-core` (`Ending`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndKind {
    Exited,
    TimedOut,
    Stopped,
    Signaled,
}

impl Finish {
    pub fn from_end(end: EndKind, code: Option<i32>, duration_ms: u64, output: String, truncated: bool) -> Self {
        let state = match end {
            EndKind::Exited if code == Some(0) => RunState::Succeeded,
            EndKind::Exited | EndKind::Signaled => RunState::Failed,
            EndKind::TimedOut => RunState::TimedOut,
            EndKind::Stopped => RunState::Stopped,
        };
        Self { state, code, duration_ms, output, truncated }
    }
}

/// Ce qui empêche, ou non, de libérer une copie (interface proposée pour US21).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloseReadiness {
    /// Exécutions encore actives dans la copie.
    pub active: Vec<String>,
    /// Exécutions à l'issue inconnue.
    pub to_verify: Vec<String>,
    /// Nettoyages interrompus, en échec ou pas finis.
    pub cleanup_incomplete: Vec<String>,
    /// Vrai : le dossier doit être gardé.
    pub keep_folder: bool,
}

/// Une étape telle que la vue la montre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepView {
    pub spec: ActionSpec,
    pub approval: ApprovalState,
    pub last: Option<RunRecord>,
    /// Peut-elle partir maintenant à la main ?
    pub gate: Result<(), Blocked>,
    /// US53 · Action « à la création » approuvée sans aucune exécution journalisée pour cette
    /// copie, alors que la copie a été créée pour cette session et que sa création n'est plus en
    /// cours dans cette instance. Calculé par [`ProjectActions::steps`] ; toujours faux depuis
    /// [`ActionLedger::steps`], qui ne sait pas d'où vient la copie.
    pub no_attempt: bool,
}

/// Identité de processus vérifiée par l'hôte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeState {
    Alive,
    Gone,
    Unknown,
}

/// Clé de stockage d'un projet : FNV-1a de son identité canonique (le fichier garde l'identité
/// complète, vérifiée à la lecture).
pub fn ledger_key(project: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in project.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("inser.agents.project-actions.{hash:016x}")
}

fn read_ledger(storage: &Storage, key: &str, project: &str) -> Result<LedgerFile, String> {
    let text = storage.try_get(key).map_err(|e| tr_format!("The project action log cannot be read: {e}", "Le journal des actions du projet est illisible : {e}"))?;
    let Some(text) = text else { return Ok(LedgerFile::empty(project)) };
    let file: LedgerFile = serde_json::from_str(&text).map_err(|e| tr_format!(
        "The project action log is damaged and was left untouched: {e}",
        "Le journal des actions du projet est abîmé et n’a pas été modifié : {e}"
    ))?;
    if file.version != LEDGER_VERSION {
        return Err(tr_format!(
            "The project action log uses version {}, unknown to this Inser. It was left untouched.",
            "Le journal des actions du projet est en version {}, inconnue de cet Inser. Il n’a pas été modifié.",
            file.version
        ));
    }
    if file.project != project {
        return Err(tr("The project action log belongs to another project.", "Le journal des actions appartient à un autre projet.").into());
    }
    Ok(file)
}

fn bounded_tail(text: &str, keep: usize) -> (String, bool) {
    if text.len() <= keep {
        return (text.to_string(), false);
    }
    let mut start = text.len() - keep;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    (text[start..].to_string(), true)
}

/// Le journal d'un projet, ouvert par une instance d'Inser (`owner`).
#[derive(Debug)]
pub struct ActionLedger {
    storage: Storage,
    key: String,
    owner: String,
    file: LedgerFile,
}

impl ActionLedger {
    // Un seul verrou supplémentaire par projet. Le départ le prend avant
    // celui du journal. Un retrait ne prend jamais le verrou du journal,
    // pour laisser les autres exécutions enregistrer leur fin.
    fn manual_guard(storage: &Storage, key: &str) -> Result<Option<crate::persist::Guard>, String> {
        storage.guard(&format!("{key}.manual")).map_err(|_| tr(
            "Cannot lock project scripts. Check the profile and try again.",
            "Impossible de verrouiller les scripts du projet. Vérifie le profil et réessaie.",
        ).into())
    }

    /// En arrière-plan, après confirmation. Le journal et ses accords ne
    /// sont jamais modifiés. Le panneau doit conserver son bouton d'arrêt
    /// pour un script encore actif, et sa vérification après une coupure.
    pub fn remove_script(
        storage: &Storage,
        file: &inser_core::backend::project_actions::manual::ScriptFile,
        id: &str,
    ) -> Result<(), String> {
        let (project, copy) = file.ledger_roots()?;
        let key = ledger_key(&project);
        let _guard = Self::manual_guard(storage, &key)?.ok_or_else(|| tr(
            "Cannot check project scripts without local profile storage.",
            "Impossible de vérifier les scripts du projet sans stockage local du profil.",
        ).to_string())?;
        let current = read_ledger(storage, &key, &project)?;
        if current.runs.iter().any(|run| run.copy == copy && run.action_id == id
            && (run.state.is_active() || run.state == RunState::ToVerify))
        {
            return Err(tr_format!(
                "Check or stop “{id}” in Project actions before removing it.",
                "Vérifie ou arrête « {id} » dans les actions du projet avant de le retirer."
            ));
        }
        file.remove(id)
    }

    /// Ouvre le journal de `project`. Illisible, abîmé ou d'une autre version : refus, rien
    /// n'est écrasé.
    pub fn open(storage: Storage, project: &str, owner: &str) -> Result<Self, String> {
        let key = ledger_key(project);
        let file = read_ledger(&storage, &key, project)?;
        Ok(Self { storage, key, owner: owner.into(), file })
    }

    pub fn file(&self) -> &LedgerFile {
        &self.file
    }

    /// Relit le journal (accord donné depuis une autre copie du même projet).
    pub fn reload(&mut self) -> Result<(), String> {
        self.file = self.read_aside()?;
        Ok(())
    }

    /// Le journal tel qu'il est sur le disque, sans l'adopter.
    fn read_aside(&self) -> Result<LedgerFile, String> {
        read_ledger(&self.storage, &self.key, &self.file.project)
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// Verrou, relecture, changement, écriture durable. Sans changement, rien n'est écrit.
    fn edit<R>(&mut self, change: impl FnOnce(&mut LedgerFile, &str) -> Result<R, Blocked>) -> Result<R, Blocked> {
        let _guard = self.storage.guard(&self.key).map_err(|e| Blocked::Storage(tr_format!(
            "The project action log is in use elsewhere: {e}",
            "Le journal des actions du projet est utilisé ailleurs : {e}"
        )))?;
        let mut file = read_ledger(&self.storage, &self.key, &self.file.project).map_err(Blocked::Storage)?;
        let before = file.clone();
        let out = change(&mut file, &self.owner)?;
        if file != before {
            self.storage.set_durable(&self.key, &file).map_err(|e| Blocked::Storage(tr_format!(
                "The project action log could not be saved: {e}",
                "Le journal des actions du projet n’a pas pu être enregistré : {e}"
            )))?;
        }
        self.file = file;
        Ok(out)
    }

    fn edit_text<R>(&mut self, change: impl FnOnce(&mut LedgerFile, &str) -> Result<R, Blocked>) -> Result<R, String> {
        self.edit(change).map_err(|b| b.message())
    }

    pub fn approval_state(&self, spec: &ActionSpec) -> ApprovalState {
        approval_state(&self.file, spec)
    }

    /// Accord explicite pour cette définition exacte ; remplace l'accord précédent de l'action.
    pub fn approve(&mut self, spec: &ActionSpec, now: i64) -> Result<(), String> {
        let approval = Approval {
            action_id: spec.id.clone(),
            kind: spec.kind,
            trigger: spec.trigger,
            cwd: spec.cwd.clone(),
            fingerprint: spec.fingerprint.clone(),
            approved_ms: now,
        };
        self.edit_text(|file, _| {
            if file.approvals.iter().any(|a| a.covers(spec)) {
                return Ok(());
            }
            file.approvals.retain(|a| a.action_id != spec.id);
            file.approvals.push(approval);
            Ok(())
        })
    }

    pub fn revoke(&mut self, action_id: &str) -> Result<(), String> {
        self.edit_text(|file, _| {
            file.approvals.retain(|a| a.action_id != action_id);
            Ok(())
        })
    }

    /// Peut-elle partir ? Pur, sur l'état connu.
    pub fn check(&self, copy: &str, spec: &ActionSpec, specs: &[ActionSpec], event: &TriggerEvent) -> Result<u32, Blocked> {
        gate(&self.file, copy, spec, specs, event)
    }

    /// Journalise le départ (état `Starting`, sur le disque) après une nouvelle vérification sur
    /// le journal relu sous verrou. Seulement ensuite l'hôte peut lancer.
    pub fn begin(&mut self, copy: &str, spec: &ActionSpec, specs: &[ActionSpec], event: &TriggerEvent, now: i64) -> Result<RunRecord, Blocked> {
        self.begin_also(copy, spec, specs, event, None, now)
    }

    /// Comme [`Self::begin`]. U53-E02 · `satisfies` : l'événement automatique que ce départ
    /// manuel satisfait aussi (la création de cette session pour une action « à la création »),
    /// inscrit comme traité sous le même verrou : aucune instance ne le relance ensuite pour lui.
    pub fn begin_also(
        &mut self,
        copy: &str,
        spec: &ActionSpec,
        specs: &[ActionSpec],
        event: &TriggerEvent,
        satisfies: Option<&TriggerEvent>,
        now: i64,
    ) -> Result<RunRecord, Blocked> {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let _manual = if spec.kind == StepKind::Run && spec.trigger == StepTrigger::Manual {
            Self::manual_guard(&self.storage, &self.key).map_err(Blocked::Storage)?
        } else {
            None
        };
        self.edit(|file, owner| {
            let attempt = gate(file, copy, spec, specs, event)?;
            // U53-E05 : la dépendance a pu réussir ailleurs depuis la décision de l'appelant ; sous
            // le verrou, la création ne lance pas l'étape.
            if event.trigger == StepTrigger::Create && satisfied_elsewhere(file, copy, spec, owner) {
                return Err(Blocked::AlreadyHandled { run_id: None });
            }
            file.seq += 1;
            let record = RunRecord {
                run_id: format!("{}-{}", file.seq, spec.id),
                copy: copy.into(),
                action_id: spec.id.clone(),
                kind: spec.kind,
                fingerprint: spec.fingerprint.clone(),
                trigger: event.trigger,
                event: event.key.clone(),
                attempt,
                state: RunState::Starting,
                owner: owner.into(),
                pid: None,
                marker: None,
                started_ms: now,
                ended_ms: None,
                duration_ms: None,
                code: None,
                output: String::new(),
                truncated: false,
                note: None,
            };
            if event.trigger != StepTrigger::Manual {
                file.handled.push(handled_key(copy, &spec.id, event));
            }
            if let Some(also) = satisfies.filter(|e| event.trigger == StepTrigger::Manual && e.trigger == spec.trigger) {
                let key = handled_key(copy, &spec.id, also);
                if !file.handled.contains(&key) {
                    file.handled.push(key);
                }
            }
            let extra = file.handled.len().saturating_sub(HANDLED_KEEP);
            file.handled.drain(..extra);
            file.runs.push(record.clone());
            prune(file);
            Ok(record)
        })
    }

    fn update_run(&mut self, run_id: &str, change: impl FnOnce(&mut RunRecord, &str) -> bool) -> Result<bool, String> {
        self.edit_text(|file, owner| Ok(file.runs.iter_mut().find(|r| r.run_id == run_id).is_some_and(|r| change(r, owner))))
    }

    /// Le processus est parti : PID et date de départ, pour le retrouver après une fermeture.
    pub fn mark_running(&mut self, run_id: &str, pid: Option<u32>, marker: Option<i64>) -> Result<bool, String> {
        self.update_run(run_id, |r, owner| {
            if r.state != RunState::Starting || r.owner != owner {
                return false;
            }
            r.state = RunState::Running;
            r.pid = pid;
            r.marker = marker;
            true
        })
    }

    /// Fin rapportée par l'hôte ; une fin répétée, ou d'une exécution d'une autre instance, est
    /// ignorée. U53-E01 : l'instance propriétaire écrit sa fin quoi qu'une autre fenêtre ait noté
    /// en rouvrant la copie (retrouvée, à vérifier) ; une exécution tranchée par l'utilisateur
    /// n'est pas réécrite.
    pub fn finish(&mut self, run_id: &str, finish: Finish, now: i64) -> Result<bool, String> {
        self.edit_text(|file, owner| {
            let Some(r) = file.runs.iter_mut().find(|r| r.run_id == run_id) else { return Ok(false) };
            if !matches!(r.state, RunState::Starting | RunState::Running | RunState::Found | RunState::ToVerify) || r.owner != owner {
                return Ok(false);
            }
            if matches!(r.state, RunState::Found | RunState::ToVerify) {
                r.note = None;
            }
            let (output, cut) = bounded_tail(&finish.output, OUTPUT_KEEP);
            r.state = finish.state;
            r.code = finish.code;
            r.duration_ms = Some(finish.duration_ms);
            r.ended_ms = Some(now);
            r.output = output;
            r.truncated = finish.truncated || cut;
            prune(file);
            Ok(true)
        })
    }

    /// Refus certain avant tout départ (vérification juste avant le lancement).
    pub fn refuse(&mut self, run_id: &str, reason: &str, now: i64) -> Result<bool, String> {
        self.update_run(run_id, |r, owner| {
            if r.state != RunState::Starting || r.owner != owner {
                return false;
            }
            r.state = RunState::Refused;
            r.ended_ms = Some(now);
            r.note = Some(reason.into());
            true
        })
    }

    /// Un processus retrouvé arrêté sur demande, identité revérifiée par l'hôte.
    pub fn found_stopped(&mut self, run_id: &str, now: i64) -> Result<bool, String> {
        self.update_run(run_id, |r, _| {
            if r.state != RunState::Found {
                return false;
            }
            r.state = RunState::Stopped;
            r.ended_ms = Some(now);
            r.note = Some(tr("Stopped after reopening. Its exit code is unknown.", "Arrêté après réouverture. Son code de fin est inconnu.").into());
            true
        })
    }

    /// Après réouverture : chaque exécution active d'une autre instance est retrouvée (vivante,
    /// même identité) ou marquée à vérifier. Rien n'est relancé.
    pub fn reconcile(&mut self, probe: &dyn Fn(u32, i64) -> ProbeState) -> Result<usize, String> {
        let verdicts: Vec<(String, RunState, Option<String>)> = self
            .file
            .runs
            .iter()
            .filter(|r| r.state.is_active() && r.owner != self.owner)
            .map(|r| match (r.state, r.pid, r.marker) {
                (RunState::Running | RunState::Found, Some(pid), Some(marker)) => match probe(pid, marker) {
                    ProbeState::Alive => (r.run_id.clone(), RunState::Found, None),
                    ProbeState::Gone => (r.run_id.clone(), RunState::ToVerify, Some(tr(
                        "Ended while Inser was closed. Its result is unknown.",
                        "Terminé pendant la fermeture d’Inser. Son résultat est inconnu.",
                    ).into())),
                    ProbeState::Unknown => (r.run_id.clone(), RunState::ToVerify, Some(tr(
                        "This system cannot confirm whether it is still running.",
                        "Ce système ne permet pas de confirmer s’il tourne encore.",
                    ).into())),
                },
                _ => (r.run_id.clone(), RunState::ToVerify, Some(tr(
                    "Inser closed before the start was confirmed.",
                    "Inser s’est fermé avant la confirmation du départ.",
                ).into())),
            })
            .collect();
        let count = verdicts.len();
        if count == 0 {
            return Ok(0);
        }
        self.edit_text(|file, owner| {
            for (run_id, state, note) in verdicts {
                if let Some(r) = file.runs.iter_mut().find(|r| r.run_id == run_id && r.state.is_active() && r.owner != owner) {
                    r.state = state;
                    if note.is_some() {
                        r.note = note;
                    }
                }
            }
            Ok(count)
        })
    }

    /// L'utilisateur a vérifié une exécution à l'issue inconnue : une nouvelle tentative devient
    /// possible.
    pub fn acknowledge(&mut self, run_id: &str, now: i64) -> Result<bool, String> {
        self.update_run(run_id, |r, _| {
            if r.state != RunState::ToVerify {
                return false;
            }
            r.state = RunState::Abandoned;
            r.ended_ms.get_or_insert(now);
            true
        })
    }

    pub fn runs_of(&self, copy: &str) -> Vec<&RunRecord> {
        self.file.runs.iter().filter(|r| r.copy == copy).collect()
    }

    pub fn last_run(&self, copy: &str, action_id: &str) -> Option<&RunRecord> {
        last_run(&self.file, copy, action_id)
    }

    /// La dernière exécution d'une dépendance de `spec` vient d'une autre instance.
    fn satisfied_elsewhere(&self, copy: &str, spec: &ActionSpec) -> bool {
        satisfied_elsewhere(&self.file, copy, spec, &self.owner)
    }

    pub fn steps(&self, copy: &str, specs: &[ActionSpec]) -> Vec<StepView> {
        specs
            .iter()
            .map(|spec| StepView {
                spec: spec.clone(),
                approval: approval_state(&self.file, spec),
                last: last_run(&self.file, copy, &spec.id).cloned(),
                gate: gate(&self.file, copy, spec, specs, &TriggerEvent::manual("")).map(|_| ()),
                no_attempt: false,
            })
            .collect()
    }

    /// US53 · La dernière exécution de l'action dans la copie selon le journal lu sur le disque
    /// maintenant, en lecture seule : l'état connu n'est pas changé.
    pub fn last_run_on_disk(&self, copy: &str, action_id: &str) -> Result<Option<String>, String> {
        let file = read_ledger(&self.storage, &self.key, &self.file.project)?;
        Ok(last_run(&file, copy, action_id).map(|r| r.run_id.clone()))
    }

    /// Ce qui retient la libération de `copy`. Un nettoyage interrompu garde le dossier.
    pub fn close_readiness(&self, copy: &str, specs: &[ActionSpec]) -> CloseReadiness {
        let runs = self.runs_of(copy);
        let active: Vec<String> = runs.iter().filter(|r| r.state.is_active()).map(|r| r.run_id.clone()).collect();
        let to_verify: Vec<String> = runs.iter().filter(|r| r.state == RunState::ToVerify).map(|r| r.run_id.clone()).collect();
        let mut cleanup_incomplete = Vec::new();
        let cleanups: HashSet<&str> = specs.iter().filter(|s| s.kind == StepKind::Cleanup).map(|s| s.id.as_str()).collect();
        let ran: HashSet<&str> = runs.iter().filter(|r| r.kind == StepKind::Cleanup).map(|r| r.action_id.as_str()).collect();
        for id in cleanups.union(&ran) {
            if let Some(last) = self.last_run(copy, id)
                && !matches!(last.state, RunState::Succeeded | RunState::Refused)
            {
                cleanup_incomplete.push(last.run_id.clone());
            }
        }
        cleanup_incomplete.sort();
        let keep_folder = !active.is_empty() || !to_verify.is_empty() || !cleanup_incomplete.is_empty();
        CloseReadiness { active, to_verify, cleanup_incomplete, keep_folder }
    }
}

fn approval_state(file: &LedgerFile, spec: &ActionSpec) -> ApprovalState {
    if file.approvals.iter().any(|a| a.covers(spec)) {
        ApprovalState::Approved
    } else if file.approvals.iter().any(|a| a.action_id == spec.id) {
        ApprovalState::Changed
    } else {
        ApprovalState::Missing
    }
}

/// La dernière exécution (la plus récente journalisée) de l'action dans la copie.
fn last_run<'a>(file: &'a LedgerFile, copy: &str, action_id: &str) -> Option<&'a RunRecord> {
    file.runs.iter().rev().find(|r| r.copy == copy && r.action_id == action_id)
}

fn satisfied_elsewhere(file: &LedgerFile, copy: &str, spec: &ActionSpec, owner: &str) -> bool {
    spec.depends_on.iter().any(|d| last_run(file, copy, d).is_some_and(|r| r.owner != owner))
}

fn gate(file: &LedgerFile, copy: &str, spec: &ActionSpec, specs: &[ActionSpec], event: &TriggerEvent) -> Result<u32, Blocked> {
    if !specs.iter().any(|s| s == spec) {
        return Err(Blocked::UnknownAction);
    }
    if event.trigger != StepTrigger::Manual && spec.trigger != event.trigger {
        return Err(Blocked::WrongTrigger);
    }
    match approval_state(file, spec) {
        ApprovalState::Approved => {}
        ApprovalState::Missing => return Err(Blocked::NeedsApproval),
        ApprovalState::Changed => return Err(Blocked::DefinitionChanged),
    }
    let runs: Vec<&RunRecord> = file.runs.iter().filter(|r| r.copy == copy && r.action_id == spec.id).collect();
    if event.trigger != StepTrigger::Manual && file.handled.contains(&handled_key(copy, &spec.id, event)) {
        let run_id = runs.iter().rev().find(|r| r.trigger == event.trigger && r.event == event.key).map(|r| r.run_id.clone());
        return Err(Blocked::AlreadyHandled { run_id });
    }
    if !event.key.is_empty()
        && let Some(r) = runs.iter().find(|r| r.trigger == event.trigger && r.event == event.key)
    {
        return Err(Blocked::AlreadyHandled { run_id: Some(r.run_id.clone()) });
    }
    if let Some(r) = runs.iter().find(|r| r.state.is_active()) {
        return Err(Blocked::AlreadyRunning { run_id: r.run_id.clone() });
    }
    if let Some(r) = runs.iter().find(|r| r.state == RunState::ToVerify) {
        return Err(Blocked::NeedsVerification { run_id: r.run_id.clone() });
    }
    for dep in &spec.depends_on {
        let Some(dep_spec) = specs.iter().find(|s| &s.id == dep) else {
            return Err(Blocked::Dependency { id: dep.clone(), reason: DepReason::Missing });
        };
        let reason = match last_run(file, copy, dep) {
            None => Some(DepReason::NeverRan),
            Some(r) if r.state.is_active() => Some(DepReason::Running),
            Some(r) if r.state == RunState::Succeeded && r.fingerprint != dep_spec.fingerprint => Some(DepReason::Changed),
            Some(r) if r.state == RunState::Succeeded => None,
            Some(_) => Some(DepReason::Failed),
        };
        if let Some(reason) = reason {
            return Err(Blocked::Dependency { id: dep.clone(), reason });
        }
    }
    Ok(runs.iter().map(|r| r.attempt).max().unwrap_or(0) + 1)
}

/// Garde toutes les exécutions actives ou à vérifier, et les dernières terminées par action.
fn prune(file: &mut LedgerFile) {
    let mut seen: HashMap<(String, String), usize> = HashMap::new();
    let mut keep = vec![true; file.runs.len()];
    for (i, r) in file.runs.iter().enumerate().rev() {
        if r.state.is_active() || r.state == RunState::ToVerify {
            continue;
        }
        let n = seen.entry((r.copy.clone(), r.action_id.clone())).or_default();
        *n += 1;
        if *n > HISTORY_PER_ACTION {
            keep[i] = false;
        }
    }
    let mut i = 0;
    file.runs.retain(|_| {
        i += 1;
        keep[i - 1]
    });
}

/// Ordre de départ : chaque dépendance avant ses dépendants, sinon l'ordre du fichier.
pub fn start_order(specs: &[ActionSpec]) -> Vec<&ActionSpec> {
    let mut out: Vec<&ActionSpec> = Vec::new();
    let mut placed: HashSet<&str> = HashSet::new();
    while out.len() < specs.len() {
        let before = out.len();
        for s in specs {
            if !placed.contains(s.id.as_str()) && s.depends_on.iter().all(|d| placed.contains(d.as_str()) || !specs.iter().any(|x| &x.id == d)) {
                placed.insert(&s.id);
                out.push(s);
            }
        }
        if out.len() == before {
            // Cycle (refusé par `inser-core`) : le reste dans l'ordre du fichier.
            out.extend(specs.iter().filter(|s| !placed.contains(s.id.as_str())));
            break;
        }
    }
    out
}

// --- Racines d'une session --------------------------------------------------------------------

/// Projet et copie d'une session, tels qu'annoncés par le journal (non encore canoniques).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRoots {
    pub project: String,
    pub copy: String,
    /// La copie est un worktree distinct du projet.
    pub worktree: bool,
}

/// Les racines d'une session pour ses actions. Exige le worktree inscrit au journal
/// (`task.created`) ou une session explicitement sur place ; jamais de déduction, jamais le
/// dossier principal à la place d'un worktree.
///
/// U53-E01 · Les Kernel 0.6.1 et 0.6.8 nomment aussi `worktree` pour une session sur place : le
/// dossier du projet. Annoncée sur place (`inPlace: true`), la session a ce dossier pour racine
/// (`worktree: false`) ; [`ProjectActions::open`] vérifie sur les chemins canoniques qu'il s'agit
/// bien du projet, sinon refus lisible ([`PanelState::Refused`]).
pub fn session_roots(repo: &str, created: Option<&JournalEvent>) -> Result<SessionRoots, String> {
    if repo.is_empty() {
        return Err(tr("The session does not name its project folder.", "La session ne nomme pas le dossier de son projet.").into());
    }
    let Some(created) = created else {
        return Err(tr(
            "The session log does not say where this copy is. Project actions stay unavailable.",
            "Le journal de la session ne dit pas où se trouve cette copie. Les actions du projet restent indisponibles.",
        )
        .into());
    };
    let in_place = flag_field(&created.payload, "inPlace") == Some(true);
    match text_field(&created.payload, "worktree").filter(|w| !w.is_empty()) {
        Some(copy) => return Ok(SessionRoots { project: repo.into(), copy, worktree: !in_place }),
        None if in_place => return Ok(SessionRoots { project: repo.into(), copy: repo.into(), worktree: false }),
        None => {}
    }
    Err(tr(
        "The worktree of this session is uncertain. Inser will not use the main folder instead.",
        "Le worktree de cette session est incertain. Inser n’utilise pas le dossier principal à sa place.",
    )
    .into())
}

/// U53-E01 · Le `worker` d'un `task.created`, même dans une charge coupée. Les Kernel 0.6.1 et
/// 0.6.8 l'écrivent dans toute session, `null` hors travailleur : `null` vaut absent (anciens
/// journaux). `Ok(true)` : un travailleur (objet) ; `Err` : une autre valeur, journal incertain.
/// U53-E02 · Une charge coupée avant la clé est incertaine aussi : rien ne part seul. Aucune
/// relecture ne rend la charge entière (l'hôte du Kernel coupe toute charge au-delà de 4 Kio).
fn journaled_worker(payload: &serde_json::Map<String, serde_json::Value>) -> Result<bool, ()> {
    use serde_json::Value;
    let Some(value) = payload.get("worker") else {
        let Some(cut) = payload.get("truncated").and_then(Value::as_str) else { return Ok(false) };
        return match cut.split_once("\"worker\":").map(|(_, rest)| rest.trim_start()) {
            None => Err(()),
            Some(rest) if rest.starts_with("null") => Ok(false),
            Some(rest) if rest.starts_with('{') => Ok(true),
            Some(_) => Err(()),
        };
    };
    match value {
        Value::Null => Ok(false),
        Value::Object(_) => Ok(true),
        _ => Err(()),
    }
}

/// U53-E01 · Le `worker` d'un `task.created` n'est ni absent, ni `null`, ni un objet.
pub(crate) fn uncertain_worker() -> String {
    tr(
        "The session log does not say whether this session is a worker. Nothing starts on its own.",
        "Le journal ne dit pas si cette session est un travailleur. Rien ne part seul.",
    )
    .into()
}

/// U53-E01 · Session annoncée sur place (`inPlace: true`) dont le `worktree` est un autre dossier.
pub(crate) fn in_place_elsewhere() -> String {
    tr(
        "This session works in place, but its log names another folder. Project actions stay unavailable.",
        "Cette session travaille sur place, mais son journal nomme un autre dossier. Les actions du projet restent indisponibles.",
    )
    .into()
}

/// Session en worktree (sans `inPlace: true`) dont le worktree est le dossier du projet.
pub(crate) fn worktree_is_project() -> String {
    tr(
        "This session’s worktree resolves to the main project folder. Project actions stay unavailable.",
        "Le worktree de cette session renvoie au dossier principal du projet. Les actions du projet restent indisponibles.",
    )
    .into()
}

/// Les racines d'une copie tout juste créée, pour ses actions « à la création » : seulement le
/// worktree inscrit au `task.created` de cette tâche. Une session sur place (aucune copie créée),
/// un travailleur (`worker` objet, copie gérée par son coordinateur ; `null` vaut absent),
/// l'événement d'une autre tâche ou un journal incertain ne déclenchent rien.
pub fn created_roots(task_id: &str, repo: &str, created: Option<&JournalEvent>) -> Result<SessionRoots, String> {
    if let Some(e) = created {
        if e.task_id != task_id || e.kind != "task.created" {
            return Err(tr("The session log answered for another session.", "Le journal a répondu pour une autre session.").into());
        }
        match journaled_worker(&e.payload) {
            Ok(false) => {}
            Ok(true) => return Err(tr("A worker’s copy belongs to its coordinator.", "La copie d’un travailleur appartient à son coordinateur.").into()),
            Err(()) => return Err(uncertain_worker()),
        }
    }
    let roots = session_roots(repo, created)?;
    if !roots.worktree {
        return Err(tr("This session works in place: no copy was created.", "Cette session travaille sur place : aucune copie n’a été créée.").into());
    }
    Ok(roots)
}

/// US53 · La copie de la session est-elle un worktree créé pour elle ? Mêmes règles que
/// [`created_roots`] (ni travailleur, ni l'événement d'une autre tâche), jamais pour un chat
/// latéral, et jamais pour une session annoncée sur place (`inPlace`), même quand le journal nomme
/// aussi son dossier `worktree`. Seules ces copies peuvent dire « aucune tentative enregistrée ».
pub fn created_copy(task_id: &str, repo: &str, created: Option<&JournalEvent>, side: bool) -> bool {
    let in_place = created.is_some_and(|e| flag_field(&e.payload, "inPlace") == Some(true));
    !side && !in_place && created_roots(task_id, repo, created).is_ok()
}

// Les accords du projet permettent des départs locaux hors bac à sable. Le terminal Bash
// n'en hérite jamais, même si le paquet propose les deux hôtes ou qu'une bascule est en cours.
fn excludes_actions(store: &crate::store::AgentsStore, task_id: &str) -> bool {
    store.is_bash() || store.switching_harness()
        || store.harness_launch.as_ref().is_some_and(|host| host.kind == crate::harness::core::HarnessKind::Bash)
        || store.tasks.get(task_id).is_some_and(|t| t.isolation == Some(crate::harness::Isolation::Bash))
}

fn same_connection(store: &crate::store::AgentsStore, task_id: &str, generation: u64) -> bool {
    store.connection_generation() == generation && !excludes_actions(store, task_id)
}

/// U53-E03 · Une session est ouverte : connue de la fenêtre, ni fermée, ni archivée, ni en cours
/// de suppression. Prédicat commun à l'attente du journal et aux créations en attente.
fn session_open(store: &crate::store::AgentsStore, task_id: &str) -> bool {
    store.tasks.contains_key(task_id) && !session_ended(store, task_id)
}

/// Création abandonnée sur un autre hôte, ou pour une session fermée, archivée ou supprimée.
fn session_ended(store: &crate::store::AgentsStore, task_id: &str) -> bool {
    excludes_actions(store, task_id)
        || store.tasks.get(task_id).is_some_and(|t| t.state == crate::harness::TaskState::Closed)
        || crate::catalog::is_archived(&store.catalog, task_id)
        || store.deleting.contains(task_id)
}

/// U53-E03 · Motif d'une création abandonnée (connexion changée, session fermée entre-temps).
fn closed_meanwhile() -> String {
    tr("The connection changed or the session was closed.", "Connexion changée ou session fermée.").into()
}

/// U53-E03 · Motif montré quand le journal ne dit toujours rien après l'attente d'une création.
pub fn silent_journal() -> String {
    tr(
        "The session log still does not say where this copy is, so nothing started on its own. Inser reads it again when this tab is shown again.",
        "Le journal de la session ne dit toujours pas où se trouve cette copie : rien n’est parti seul. Inser le relit quand cet onglet est de nouveau affiché.",
    )
    .into()
}

// --- Hôte ------------------------------------------------------------------------------------

/// Définitions d'une copie, identités canoniques comprises.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    pub project: String,
    pub copy: String,
    pub specs: Vec<ActionSpec>,
    /// Pas de fichier `.inser/actions.json`.
    pub absent: bool,
    /// Définition refusée : seule sa lecture est permise.
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchRequest {
    pub run_id: String,
    pub copy: String,
    pub action_id: String,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Started {
    pub pid: Option<u32>,
    pub marker: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostEvent {
    Output(String),
    Finished(Finish),
}

/// Les effets des actions de projet. `start` revérifie la définition (empreinte approuvée),
/// le dossier et le programme juste avant le départ ; une erreur garantit qu'aucun processus
/// n'est parti. `stop` n'arrête que l'enfant détenu pour `run_id`.
pub trait ActionHost: 'static {
    fn load(&self, project: String, copy: String, cx: &App) -> LocalBoxFuture<'static, Result<Loaded, String>>;
    fn start(&self, launch: LaunchRequest, events: mpsc::UnboundedSender<HostEvent>, cx: &App) -> LocalBoxFuture<'static, Result<Started, String>>;
    fn stop(&self, run_id: &str) -> bool;
    fn probe(&self, pid: u32, marker: i64) -> ProbeState;
    fn stop_found(&self, pid: u32, marker: i64) -> Result<(), String>;
    /// Faux : aucun effet possible (fenêtre sans hôte réel, harness simulé) ; rien n'est tenté
    /// sans geste de l'utilisateur.
    fn available(&self) -> bool {
        true
    }
}

/// Sans hôte inscrit : lecture et effets indisponibles, dit clairement.
pub struct UnavailableHost;

fn unavailable() -> String {
    tr("Project actions are not available in this window.", "Les actions du projet ne sont pas disponibles dans cette fenêtre.").into()
}

impl ActionHost for UnavailableHost {
    fn load(&self, _: String, _: String, _: &App) -> LocalBoxFuture<'static, Result<Loaded, String>> {
        Box::pin(futures::future::ready(Err(unavailable())))
    }
    fn start(&self, _: LaunchRequest, _: mpsc::UnboundedSender<HostEvent>, _: &App) -> LocalBoxFuture<'static, Result<Started, String>> {
        Box::pin(futures::future::ready(Err(unavailable())))
    }
    fn stop(&self, _: &str) -> bool {
        false
    }
    fn probe(&self, _: u32, _: i64) -> ProbeState {
        ProbeState::Unknown
    }
    fn stop_found(&self, _: u32, _: i64) -> Result<(), String> {
        Err(unavailable())
    }
    fn available(&self) -> bool {
        false
    }
}

// --- Store ------------------------------------------------------------------------------------

/// Les actions d'une copie ouverte.
pub struct CopyActions {
    pub project: String,
    pub copy: String,
    /// U53-E01 · La copie est un worktree distinct du projet ; faux : session sur place, dont la
    /// racine est le dossier du projet.
    pub worktree: bool,
    pub specs: Vec<ActionSpec>,
    pub absent: bool,
    pub definition_error: Option<String>,
    pub ledger: ActionLedger,
    /// Sortie des exécutions en cours, bornée, non conservée.
    pub live: HashMap<String, String>,
    /// Dernier refus ou erreur à montrer.
    pub notice: Option<String>,
    /// Événements automatiques encore à faire avancer (dépendances en attente), en mémoire
    /// seulement : après réouverture rien ne repart seul.
    pending: Vec<Pending>,
    /// Fins attendues par une fermeture.
    waiters: Vec<futures::channel::oneshot::Sender<()>>,
}

/// Un événement automatique en attente.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Pending {
    event: TriggerEvent,
    /// U53-E02 · La connexion qui a reçu la création : à son changement, l'événement est
    /// abandonné ([`ProjectActions::advance`]). `None` : sans lien à une connexion.
    generation: Option<u64>,
    /// Les actions que l'événement ne lance pas. Fermeture : les nettoyages lancés à la main ici
    /// depuis son arrivée ; ce geste les a faits. Création : celles sans accord valable à son
    /// arrivée ; les approuver ensuite ne les lance pas (recette RC53D-A01), et un lancement à la
    /// main la satisfait au journal ([`ActionLedger::begin_also`]), pour toutes les instances.
    skip: HashSet<String>,
}

/// U53-E03 · Une création reçue par le raccord 3, liée à sa connexion et à sa session.
fn linked_creation(p: &Pending) -> bool {
    p.event.trigger == StepTrigger::Create && p.generation.is_some()
}

impl CopyActions {
    /// U53-E04 · Point de décision unique, commun à l'affichage ([`ProjectActions::steps`]) et au
    /// départ ([`ProjectActions::advance`]) : l'événement en attente `p` lancera-t-il encore `spec`
    /// de lui-même ? Non pour une action qu'il retient (`skip`) ou qu'il a déjà traitée, ni pour
    /// celle qu'il doit retenir ([`Self::held_back`]).
    fn awaits(&self, spec: &ActionSpec, p: &Pending) -> bool {
        spec.trigger == p.event.trigger
            && !p.skip.contains(&spec.id)
            && !self.held_back(spec, &p.event)
            && !matches!(self.ledger.check(&self.copy, spec, &self.specs, &p.event), Err(Blocked::AlreadyHandled { .. }))
    }

    /// Une création ne lance plus d'elle-même une étape sans accord valable, ni une étape prête
    /// grâce à une autre instance : la ligne dit alors « aucune tentative enregistrée »
    /// ([`StepView::no_attempt`]), ou demande l'accord, et l'étape ne part plus qu'à la main.
    fn held_back(&self, spec: &ActionSpec, event: &TriggerEvent) -> bool {
        event.trigger == StepTrigger::Create
            && match self.ledger.check(&self.copy, spec, &self.specs, event) {
                Err(Blocked::NeedsApproval | Blocked::DefinitionChanged) => true,
                Ok(_) => self.ledger.satisfied_elsewhere(&self.copy, spec),
                Err(_) => false,
            }
    }

    /// U53-E05 · Inscrit pour de bon dans `skip` ce qui vient d'être retenu : relancer ensuite la
    /// dépendance ici, ou approuver de nouveau, ne fait plus partir l'étape seule. Appelé après
    /// chaque relecture du journal.
    fn hold_back(&mut self) {
        let mut pending = std::mem::take(&mut self.pending);
        for p in &mut pending {
            let held: Vec<String> = self.specs.iter().filter(|s| s.trigger == p.event.trigger && self.held_back(s, &p.event)).map(|s| s.id.clone()).collect();
            p.skip.extend(held);
        }
        self.pending = pending;
    }
}

/// U53-E03 · Les accords sont figés à l'arrivée d'une création : le journal est relu, puis tout
/// ce qui n'a pas d'accord valable à cet instant est retenu, avant tout départ. Approuver ensuite
/// ne lance pas ; une étape approuvée qui attend une dépendance part toujours. Fermeture : rien
/// de retenu d'avance.
fn frozen_skip(c: &mut CopyActions, event: &TriggerEvent) -> Result<HashSet<String>, String> {
    if event.trigger != StepTrigger::Create {
        return Ok(HashSet::new());
    }
    c.ledger.reload()?;
    let unapproved = c.specs.iter().filter(|s| s.trigger == StepTrigger::Create && c.ledger.approval_state(s) != ApprovalState::Approved);
    Ok(unapproved.map(|s| s.id.clone()).collect())
}

/// Suite donnée à une création de session (raccord 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreatedOutcome {
    /// Rien à faire : hôte indisponible, connexion changée, session inconnue ou sans copie neuve.
    Skipped(String),
    /// La copie n'a pas pu être ouverte ; le motif est dans `panels`.
    Failed(String),
    /// Départs tentés pour l'événement de création (ceux déjà traités n'y figurent pas).
    Triggered(Vec<(String, Result<String, Blocked>)>),
}

/// Ce que la vue montre pour une session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelState {
    Loading,
    Error(String),
    /// U53-E01 · La session annonce sa copie, mais Inser refuse de l'utiliser : le motif se lit
    /// dans le panneau.
    Refused(String),
    /// U53-E03 · La création de la session a été signalée, mais son journal ne dit toujours pas où
    /// est sa copie après l'attente : le motif se lit, et la vue relit le journal quand l'onglet
    /// réapparaît ([`ProjectActions::reread_silent`]). Motif : [`silent_journal`], composé au
    /// rendu dans la langue de l'application.
    Silent,
    Ready,
}

pub struct ProjectActions {
    host: Rc<dyn ActionHost>,
    owner: String,
    /// Stockage imposé ([`Self::use_storage`]) ; sinon celui de l'application.
    storage: Option<Storage>,
    pub panels: HashMap<String, PanelState>,
    pub copies: HashMap<String, CopyActions>,
    /// US53 · Sessions dont la copie a été créée pour elles ([`created_copy`]).
    created_copies: HashSet<String>,
    /// US53 · Créations confirmées dont le déclencheur n'est pas encore passé dans cette
    /// instance (`starting` du store est retiré avant). Partagé avec la garde [`Creating`].
    /// U53-E04 : compte et connexion qui a reçu la création.
    creating: Rc<std::cell::RefCell<HashMap<String, (u32, u64)>>>,
    /// U53-E03 · Sessions fermées, archivées ou supprimées pendant leur création ou pendant que
    /// leur création attendait : plus rien ne part pour elle, même après reprise. U53-E04 : aussi
    /// celles dont la création a perdu sa connexion (pendant l'attente du journal ou en attente
    /// d'une dépendance). Gardé hors des créations en attente : un signal de création répété
    /// ensuite, même sur la nouvelle connexion, ne la rend pas.
    ended: HashSet<String>,
    /// U53-E03 · Observation du store des sessions ([`Self::drop_stale_creations`]).
    watch: Option<gpui_kit::Subscription>,
}

/// US53 · Une création en cours dans cette instance, retirée quand la tâche de création se
/// termine ou est abandonnée (compte : un signal répété ne retire pas celle d'avant).
struct Creating(Rc<std::cell::RefCell<HashMap<String, (u32, u64)>>>, String);

impl Creating {
    fn new(set: &Rc<std::cell::RefCell<HashMap<String, (u32, u64)>>>, task_id: &str, generation: u64) -> Self {
        set.borrow_mut().entry(task_id.to_string()).or_insert((0, generation)).0 += 1;
        Self(set.clone(), task_id.to_string())
    }
}

impl Drop for Creating {
    fn drop(&mut self) {
        let mut set = self.0.borrow_mut();
        if let Some((n, _)) = set.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                set.remove(&self.1);
            }
        }
    }
}

pub(crate) struct ProjectActionsGlobal(pub(crate) Entity<ProjectActions>);
impl Global for ProjectActionsGlobal {}

impl ProjectActions {
    pub fn new(host: Rc<dyn ActionHost>) -> Self {
        Self {
            host,
            owner: format!("inser-{:016x}", rand::random::<u64>()),
            storage: None,
            panels: HashMap::new(),
            copies: HashMap::new(),
            created_copies: HashSet::new(),
            creating: Rc::default(),
            ended: HashSet::new(),
            watch: None,
        }
    }

    pub fn global(cx: &mut App) -> Entity<ProjectActions> {
        if let Some(g) = cx.try_global::<ProjectActionsGlobal>() {
            return g.0.clone();
        }
        let entity = cx.new(|_| ProjectActions::new(Rc::new(UnavailableHost)));
        cx.set_global(ProjectActionsGlobal(entity.clone()));
        entity
    }

    /// Pose `entity` comme store global (fixture de recette, tests).
    pub fn set_global(cx: &mut App, entity: Entity<ProjectActions>) {
        cx.set_global(ProjectActionsGlobal(entity));
    }

    /// Le store global s'il existe déjà (sans le créer).
    pub fn try_global(cx: &App) -> Option<Entity<ProjectActions>> {
        cx.try_global::<ProjectActionsGlobal>().map(|g| g.0.clone())
    }

    /// Raccord : l'hôte réel (`inser-core`) inscrit par l'application.
    pub fn set_host(&mut self, host: Rc<dyn ActionHost>) {
        self.host = host;
    }

    /// Stockage imposé aux sessions ouvertes ensuite (fixture de recette : en mémoire).
    pub fn use_storage(&mut self, storage: Storage) {
        self.storage = Some(storage);
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    fn now(&self) -> i64 {
        crate::now_ms()
    }

    #[cfg(test)]
    pub(crate) fn set_owner(&mut self, owner: &str) {
        self.owner = owner.into();
    }

    // Une lecture d'avant la bascule ne fait plus foi. À la réouverture, le panneau
    // redemandera les racines au lieu de rester en chargement ou de reprendre un accord.
    fn stale_read(&mut self, task_id: &str, cx: &mut Context<Self>) -> String {
        if matches!(self.panels.get(task_id), Some(PanelState::Loading)) {
            self.panels.insert(task_id.into(), PanelState::Silent);
            cx.notify();
        }
        closed_meanwhile()
    }

    /// Ouvre la session : racines strictes depuis son journal, puis [`Self::open`].
    pub fn open_session(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let store = crate::store::AgentsStore::global(cx);
        if excludes_actions(store.read(cx), task_id) {
            return Task::ready(Err(unavailable()));
        }
        let generation = store.read(cx).connection_generation();
        let Some(task) = store.read(cx).tasks.get(task_id).cloned() else {
            let error: String = tr("This window does not know this session", "session inconnue de la fenêtre").into();
            self.panels.insert(task_id.into(), PanelState::Error(error.clone()));
            return Task::ready(Err(error));
        };
        let side = crate::catalog::is_side(&store.read(cx).catalog, task_id);
        let key = store.read(cx).preview.task_key();
        let client = crate::harness::harness_client(cx);
        let task_id = task_id.to_string();
        let was_silent = matches!(self.panels.get(&task_id), Some(PanelState::Silent));
        self.panels.insert(task_id.clone(), PanelState::Loading);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let created = client
                .journal(crate::harness::JournalCall { limit: 1, kind: Some("task.created".into()), task_id: Some(task_id.clone()), ..Default::default() })
                .await;
            if let Ok(events) = &created
                && store.read_with(cx, |s, _| same_connection(s, &task_id, generation))
            {
                store.update(cx, |s, cx| s.preview.remember_page(key, events, cx)).await;
            }
            let created = created.ok().and_then(|e| e.into_iter().next());
            let fresh = created_copy(&task_id, &task.repo, created.as_ref(), side);
            let roots = session_roots(&task.repo, created.as_ref());
            let opened = this.update(cx, |t, cx| match roots {
                _ if !same_connection(store.read(cx), &task_id, generation) => Err(t.stale_read(&task_id, cx)),
                Ok(roots) => {
                    t.mark_created_copy(&task_id, fresh);
                    Ok(t.open(&task_id, roots, cx))
                }
                Err(e) => {
                    // U53-E03 : journal toujours muet après l'attente de la création : le motif se
                    // lit, et la vue le relira.
                    let silent = created.is_none() && (was_silent || matches!(t.panels.get(&task_id), Some(PanelState::Silent)));
                    let (state, e) = if silent { (PanelState::Silent, silent_journal()) } else { (PanelState::Error(e.clone()), e) };
                    t.panels.insert(task_id.clone(), state);
                    cx.notify();
                    Err(e)
                }
            });
            match opened {
                Ok(Ok(task)) => task.await,
                Ok(Err(e)) => Err(e),
                Err(_) => Err(unavailable()),
            }
        })
    }

    /// Raccord 3 · une session en worktree vient d'être créée, création confirmée par le harness
    /// sur la connexion `generation` : ouvre sa copie (worktree du `task.created`, strict) puis
    /// envoie l'événement de création ([`created_event_key`]). Seules les actions approuvées « à
    /// la création » partent, une fois par copie, même si le signal est répété ou rejoué depuis
    /// une autre fenêtre. Rien sans hôte réel, sur une autre connexion, ni pour une session sur
    /// place, un chat latéral ou un travailleur. Un refus de départ reste visible dans le panneau (notice et
    /// exécution « non lancée ») ; il n'affecte jamais la session.
    pub fn session_created(&mut self, task_id: &str, generation: u64, cx: &mut Context<Self>) -> Task<CreatedOutcome> {
        if !self.host.available() {
            return Task::ready(CreatedOutcome::Skipped(unavailable()));
        }
        let store = crate::store::AgentsStore::global(cx);
        let key = store.read(cx).preview.task_key();
        let source = store.clone();
        let current = move |id: &str, cx: &App| same_connection(store.read(cx), id, generation);
        let (repo, side) = {
            let s = crate::store::AgentsStore::global(cx).read(cx);
            (s.tasks.get(task_id).map(|t| t.repo.clone()), crate::catalog::is_side(&s.catalog, task_id))
        };
        if side {
            return Task::ready(CreatedOutcome::Skipped(tr("A side chat has no copy of its own to prepare.", "Un chat latéral n’a pas de copie propre à préparer.").into()));
        }
        let Some(repo) = repo.filter(|_| current(task_id, cx)) else {
            return Task::ready(CreatedOutcome::Skipped(tr("The connection changed or the session is unknown.", "Connexion changée ou session inconnue.").into()));
        };
        let client = crate::harness::harness_client(cx);
        let task_id = task_id.to_string();
        // U53-E04 : une création encore en cours ici, reçue sur une autre connexion, est
        // invalidée ; le nouveau signal ne la remplace pas.
        if self.creating.borrow().get(&task_id).is_some_and(|(_, g)| *g != generation) {
            self.ended.insert(task_id.clone());
        }
        if self.ended.contains(&task_id) {
            return Task::ready(CreatedOutcome::Skipped(closed_meanwhile()));
        }
        self.watch_sessions(cx);
        // US53 : jusqu'au déclencheur (ou jusqu'à l'abandon), la copie ne dit pas « aucune
        // tentative enregistrée ». La garde se retire à la fin de la tâche, quel qu'en soit le
        // chemin.
        let creating = Creating::new(&self.creating, &task_id, generation);
        cx.spawn(async move |this, cx| {
            let _creating = creating;
            // U53-E02/E03 : connexion inchangée et session toujours ouverte, jamais fermée depuis
            // le signal (même prédicat que l'abandon d'une création en attente). U53-E04 : une
            // connexion changée invalide la création pour de bon.
            let alive = |t: &mut Self, cx: &mut Context<Self>| {
                if !current(&task_id, cx) {
                    t.ended.insert(task_id.clone());
                    return false;
                }
                t.creation_open(&task_id, cx)
            };
            let read = || client.journal(crate::harness::JournalCall { limit: 1, kind: Some("task.created".into()), task_id: Some(task_id.clone()), ..Default::default() });
            // U53-E02 : le Kernel répond à `harness_start` avant d'écrire `task.created` (180 à
            // 290 ms mesurés). Quelques relectures espacées, sur la même connexion, tant que la
            // session reste ouverte ; sans réponse, rien ne part. U53-E03 : une seule échéance
            // ([`CREATED_WAIT_MS`]) borne pauses et lectures ; une lecture qui ne répond pas ne
            // la prolonge pas.
            let executor = cx.background_executor().clone();
            let deadline = executor.now() + std::time::Duration::from_millis(CREATED_WAIT_MS);
            let mut pauses = CREATED_RETRY_MS.into_iter();
            let mut created = None;
            loop {
                let left = deadline.saturating_duration_since(executor.now());
                if left.is_zero() {
                    break;
                }
                let answer = futures::future::select(Box::pin(read()), executor.timer(left)).await;
                let futures::future::Either::Left((answer, _)) = answer else { break };
                if !this.update(cx, |t, cx| alive(t, cx)).unwrap_or(false) {
                    return CreatedOutcome::Skipped(closed_meanwhile());
                }
                if let Ok(events) = &answer {
                    source.update(cx, |s, cx| {
                        s.preview.confirm_creation(key.clone(), &task_id, events, generation, s.connection_generation(), cx)
                    }).detach();
                }
                // U53-E04 : réponse et minuteur prêts ensemble, `select` rend la réponse ;
                // l'échéance l'emporte quand même.
                if executor.now() >= deadline {
                    break;
                }
                created = answer.ok().and_then(|e| e.into_iter().next());
                if created.is_some() {
                    break;
                }
                let Some(pause) = pauses.next() else { break };
                let pause = std::time::Duration::from_millis(pause).min(deadline.saturating_duration_since(executor.now()));
                executor.timer(pause).await;
                if !this.update(cx, |t, cx| alive(t, cx)).unwrap_or(false) {
                    return CreatedOutcome::Skipped(closed_meanwhile());
                }
            }
            let roots = match created_roots(&task_id, &repo, created.as_ref()) {
                Ok(roots) => roots,
                Err(e) => {
                    // U53-E03 : journal toujours muet après l'attente : le panneau le dit (au lieu
                    // d'une erreur masquée et gardée), et la vue le relit quand l'onglet réapparaît.
                    if created.is_none() {
                        let _ = this.update(cx, |t, cx| {
                            if alive(t, cx) && !matches!(t.panels.get(&task_id), Some(PanelState::Ready | PanelState::Refused(_))) {
                                t.panels.insert(task_id.clone(), PanelState::Silent);
                                cx.notify();
                            }
                        });
                    }
                    return CreatedOutcome::Skipped(e);
                }
            };
            let opening = this.update(cx, |t, cx| {
                if !alive(t, cx) {
                    return None;
                }
                t.mark_created_copy(&task_id, true);
                Some((!t.copies.contains_key(&task_id)).then(|| t.open(&task_id, roots, cx)))
            });
            match opening {
                Ok(Some(Some(opening))) => {
                    if let Err(e) = opening.await {
                        return CreatedOutcome::Failed(e);
                    }
                }
                Ok(Some(None)) => {}
                Ok(None) | Err(_) => return CreatedOutcome::Skipped(tr("The connection changed.", "Connexion changée.").into()),
            }
            this.update(cx, |t, cx| {
                // U53-E03 : juste avant le déclencheur, la session est toujours ouverte (une
                // fermeture pendant la dernière lecture ou le chargement de la copie compte).
                if !alive(t, cx) {
                    return CreatedOutcome::Skipped(closed_meanwhile());
                }
                let results = t.trigger_on(&task_id, TriggerEvent::created(created_event_key(&task_id)), Some(generation), cx);
                // Un départ automatique ne pose pas de notice d'ordinaire (un accord manquant est
                // normal) ; un journal inutilisable, si : rien n'est parti et il faut le dire.
                let broken = results.iter().find_map(|(_, r)| match r {
                    Err(b @ (Blocked::Storage(_) | Blocked::Unavailable(_))) => Some(b.message()),
                    _ => None,
                });
                if broken.is_some() {
                    t.set_notice(&task_id, broken, cx);
                }
                CreatedOutcome::Triggered(results)
            })
            .unwrap_or_else(|_| CreatedOutcome::Skipped(unavailable()))
        })
    }

    /// [`Self::session_created`] sur le store global, s'il existe : une fenêtre sans actions de
    /// projet n'en crée pas pour autant.
    pub fn on_session_created(task_id: &str, generation: u64, cx: &mut App) {
        if let Some(actions) = Self::try_global(cx) {
            actions.update(cx, |a, cx| a.session_created(task_id, generation, cx)).detach();
        }
    }

    /// Lit les définitions de la copie, ouvre le journal du projet et retrouve ou marque à
    /// vérifier les exécutions d'une instance précédente.
    pub fn open(&mut self, task_id: &str, roots: SessionRoots, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let storage = self.storage.clone().unwrap_or_else(|| storage(cx));
        self.open_in(task_id, roots, storage, cx)
    }

    /// Comme [`Self::open`], avec un stockage donné (fixture de recette : en mémoire).
    pub fn open_in(&mut self, task_id: &str, roots: SessionRoots, storage: Storage, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let store = crate::store::AgentsStore::try_global(cx);
        if store.as_ref().is_some_and(|s| excludes_actions(s.read(cx), task_id)) {
            return Task::ready(Err(unavailable()));
        }
        let source = store.map(|s| (s.read(cx).connection_generation(), s));
        let task_id = task_id.to_string();
        self.panels.insert(task_id.clone(), PanelState::Loading);
        cx.notify();
        let load = self.host.load(roots.project.clone(), roots.copy.clone(), cx);
        cx.spawn(async move |this, cx| {
            let loaded = load.await;
            this.update(cx, |t, cx| {
                if source.as_ref().is_some_and(|(g, s)| !same_connection(s.read(cx), &task_id, *g)) {
                    return Err(t.stale_read(&task_id, cx));
                }
                let state = match t.opened(&task_id, roots, loaded, storage) {
                    Ok(()) => PanelState::Ready,
                    Err(state) => state,
                };
                let result = match &state {
                    PanelState::Error(e) | PanelState::Refused(e) => Err(e.clone()),
                    PanelState::Silent => Err(silent_journal()),
                    PanelState::Loading | PanelState::Ready => Ok(()),
                };
                t.panels.insert(task_id.clone(), state);
                cx.notify();
                result
            })
            .unwrap_or_else(|_| Err(unavailable()))
        })
    }

    /// Chemins canoniques comparés : un worktree qui est le projet, ou une session sur place dont
    /// le dossier n'est pas le projet, est refusé avec son motif ([`PanelState::Refused`]).
    fn opened(&mut self, task_id: &str, roots: SessionRoots, loaded: Result<Loaded, String>, storage: Storage) -> Result<(), PanelState> {
        let loaded = loaded.map_err(PanelState::Error)?;
        if roots.worktree && loaded.copy == loaded.project {
            return Err(PanelState::Refused(worktree_is_project()));
        }
        if !roots.worktree && loaded.copy != loaded.project {
            return Err(PanelState::Refused(in_place_elsewhere()));
        }
        let mut ledger = ActionLedger::open(storage, &loaded.project, &self.owner).map_err(PanelState::Error)?;
        let host = self.host.clone();
        ledger.reconcile(&|pid, marker| host.probe(pid, marker)).map_err(PanelState::Error)?;
        let previous = self.copies.remove(task_id);
        self.copies.insert(task_id.into(), CopyActions {
            project: loaded.project,
            copy: loaded.copy,
            worktree: roots.worktree,
            specs: loaded.specs,
            absent: loaded.absent,
            definition_error: loaded.error,
            ledger,
            live: previous.as_ref().map(|p| p.live.clone()).unwrap_or_default(),
            notice: None,
            pending: previous.map(|p| p.pending).unwrap_or_default(),
            waiters: Vec::new(),
        });
        Ok(())
    }

    /// Les étapes de la session, avec le signal US53 ([`StepView::no_attempt`]) : seulement pour
    /// une copie créée pour cette session, hors création en cours, hors action que l'événement de
    /// création encore en attente dans cette instance lancera à la réussite de ses dépendances, et
    /// hors définition refusée. U53-E03 : une étape dont toutes les dépendances ont réussi et qui
    /// n'est pas partie ici n'attend plus rien ; elle le dit. U53-E04 : « attendre » est décidé
    /// au même point que le départ automatique (`CopyActions::awaits`) : une ligne qui dit « aucune
    /// tentative » ne part jamais seule.
    pub fn steps(&self, task_id: &str) -> Vec<StepView> {
        let Some(c) = self.copies.get(task_id) else { return vec![] };
        let eligible = self.created_copies.contains(task_id)
            && !self.creating.borrow().contains_key(task_id)
            && c.definition_error.is_none();
        let waiting = |spec: &ActionSpec| c.pending.iter().any(|p| c.awaits(spec, p));
        let mut steps = c.ledger.steps(&c.copy, &c.specs);
        for s in &mut steps {
            s.no_attempt = eligible && !waiting(&s.spec) && s.spec.trigger == StepTrigger::Create && s.approval == ApprovalState::Approved && s.last.is_none();
        }
        steps
    }

    /// U53-E03 · La session d'une création est-elle encore ouverte ? Connue, ni fermée, ni
    /// archivée, ni en suppression, et jamais fermée depuis le signal dans cette instance. Une
    /// fermeture vue (fermée, archivée, en suppression) est retenue pour de bon : une reprise ne
    /// rend pas la création. Une session momentanément absente (reconnexion) n'est pas fermée.
    fn creation_open(&mut self, task_id: &str, cx: &mut Context<Self>) -> bool {
        if self.ended.contains(task_id) {
            return false;
        }
        let store = crate::store::AgentsStore::global(cx);
        let s = store.read(cx);
        if session_open(s, task_id) {
            return true;
        }
        if session_ended(s, task_id) {
            self.ended.insert(task_id.to_string());
        }
        false
    }

    /// U53-E03 · Observe le store des sessions, une fois.
    fn watch_sessions(&mut self, cx: &mut Context<Self>) {
        if self.watch.is_none() {
            let store = crate::store::AgentsStore::global(cx);
            self.watch = Some(cx.observe(&store, |t: &mut Self, _, cx| t.drop_stale_creations(cx)));
        }
    }

    /// U53-E03 · À chaque changement du store : une session fermée, archivée ou supprimée pendant
    /// sa création, ou pendant que sa création attendait, perd cette création pour de bon ; une
    /// création d'une connexion qui n'est plus la courante est abandonnée aussitôt. Les étapes
    /// restantes le disent ([`StepView::no_attempt`]) sans attendre une autre fin. U53-E04 :
    /// connexion changée, la création est invalidée pour de bon aussi (`ended`).
    fn drop_stale_creations(&mut self, cx: &mut Context<Self>) {
        let now = crate::store::AgentsStore::global(cx).read(cx).connection_generation();
        let mut watched: Vec<String> = Vec::new();
        for (id, (_, generation)) in self.creating.borrow().iter() {
            if *generation != now {
                self.ended.insert(id.clone());
            }
            watched.push(id.clone());
        }
        watched.extend(self.copies.iter().filter(|(_, c)| c.pending.iter().any(linked_creation)).map(|(id, _)| id.clone()));
        if watched.is_empty() {
            return;
        }
        let ended: Vec<String> = watched.into_iter().filter(|id| !self.creation_open(id, cx)).collect();
        let mut changed = !ended.is_empty();
        for (id, c) in self.copies.iter_mut() {
            let before = c.pending.len();
            if c.pending.iter().any(|p| linked_creation(p) && p.generation != Some(now)) {
                self.ended.insert(id.clone());
            }
            let gone = self.ended.contains(id);
            c.pending.retain(|p| !linked_creation(p) || !gone);
            changed |= c.pending.len() != before;
        }
        if changed {
            cx.notify();
        }
    }

    /// U53-E03 · L'onglet de la session réapparaît : un panneau resté muet faute de journal
    /// ([`PanelState::Silent`]) relit le journal. Rien d'autre n'est relu. Vrai : relecture lancée.
    pub fn reread_silent(&mut self, task_id: &str, cx: &mut Context<Self>) -> bool {
        if !matches!(self.panels.get(task_id), Some(PanelState::Silent)) {
            return false;
        }
        self.open_session(task_id, cx).detach();
        true
    }

    fn mark_created_copy(&mut self, task_id: &str, created: bool) {
        if created {
            self.created_copies.insert(task_id.into());
        } else {
            self.created_copies.remove(task_id);
        }
    }

    fn set_notice(&mut self, task_id: &str, notice: Option<String>, cx: &mut Context<Self>) {
        if let Some(c) = self.copies.get_mut(task_id) {
            c.notice = notice;
        }
        cx.notify();
    }

    /// Accord explicite de l'utilisateur pour la définition affichée.
    pub fn approve(&mut self, task_id: &str, action_id: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let now = self.now();
        let Some(c) = self.copies.get_mut(task_id) else { return Err(unavailable()) };
        if c.definition_error.is_some() {
            return Err(tr("A refused definition can only be read.", "Une définition refusée se lit seulement.").into());
        }
        let spec = c.specs.iter().find(|s| s.id == action_id).cloned().ok_or_else(|| Blocked::UnknownAction.message())?;
        let result = c.ledger.approve(&spec, now);
        c.hold_back();
        self.sync_project(task_id);
        self.set_notice(task_id, result.as_ref().err().cloned(), cx);
        result
    }

    pub fn revoke(&mut self, task_id: &str, action_id: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(c) = self.copies.get_mut(task_id) else { return Err(unavailable()) };
        let result = c.ledger.revoke(action_id);
        c.hold_back();
        self.sync_project(task_id);
        cx.notify();
        result
    }

    /// Les autres copies ouvertes du même projet relisent les accords.
    fn sync_project(&mut self, task_id: &str) {
        let Some(project) = self.copies.get(task_id).map(|c| c.project.clone()) else { return };
        for (id, c) in self.copies.iter_mut() {
            if id != task_id && c.project == project {
                match c.ledger.reload() {
                    Ok(()) => c.hold_back(),
                    Err(e) => c.notice = Some(e),
                }
            }
        }
    }

    /// Départ manuel (lancement, relance ciblée d'une étape en échec).
    pub fn run(&mut self, task_id: &str, action_id: &str, cx: &mut Context<Self>) -> Result<String, Blocked> {
        let key = format!("manual-{:016x}", rand::random::<u64>());
        self.start_one(task_id, action_id, &TriggerEvent::manual(key), cx)
    }

    /// US53 · Clic sur Lancer d'une ligne qui dit « aucune tentative enregistrée pour cette copie »
    /// ([`StepView::no_attempt`]). Le journal est lu sur le disque, en lecture seule, sans rien
    /// adopter dans l'état connu. S'il montre pour cette copie et cette action une exécution autre
    /// que `seen` (celle que la vue a déjà signalée pour cette ligne), rien ne part :
    /// [`Blocked::StartedElsewhere`]. Aucune notice : elle est commune à toutes les vues de la
    /// session, alors que seule la vue cliquée sait ce qu'elle a déjà signalé ; c'est elle qui le
    /// dit, sur la ligne.
    /// Sinon (aucune exécution, toujours `seen`, journal illisible, ou ligne sans le signal) :
    /// départ manuel ordinaire ([`Self::run`]), qui refuse déjà un chevauchement.
    pub fn run_unrecorded(&mut self, task_id: &str, action_id: &str, seen: Option<&str>, cx: &mut Context<Self>) -> Result<String, Blocked> {
        let signalled = self.steps(task_id).iter().any(|s| s.spec.id == action_id && s.no_attempt);
        let found = self.copies.get(task_id).filter(|_| signalled).and_then(|c| c.ledger.last_run_on_disk(&c.copy, action_id).ok().flatten());
        if let Some(run_id) = found
            && seen != Some(run_id.as_str())
        {
            return Err(Blocked::StartedElsewhere { run_id });
        }
        self.run(task_id, action_id, cx)
    }

    /// Événement automatique (création ou fermeture de la copie). Répété, il ne relance rien.
    /// Les dépendants partent à la réussite de leurs dépendances. Quelle qu'en soit l'issue, une
    /// action « à la création » lancée à la main dans cette session (n'importe quelle instance,
    /// même avant l'événement) ne part pas pour la création (U53-E02), et un nettoyage lancé à la
    /// main dans cette instance depuis l'arrivée de la fermeture ne part pas pour elle. U53-E01 :
    /// une session sur place n'a aucune copie créée ni à libérer : rien d'automatique ne part
    /// pour elle.
    pub fn trigger(&mut self, task_id: &str, event: TriggerEvent, cx: &mut Context<Self>) -> Vec<(String, Result<String, Blocked>)> {
        self.trigger_on(task_id, event, None, cx)
    }

    /// Comme [`Self::trigger`] ; `generation` : la connexion qui a reçu l'événement (U53-E02).
    fn trigger_on(&mut self, task_id: &str, event: TriggerEvent, generation: Option<u64>, cx: &mut Context<Self>) -> Vec<(String, Result<String, Blocked>)> {
        if self.copies.get(task_id).is_some_and(|c| !c.worktree)
            || crate::store::AgentsStore::try_global(cx).is_some_and(|s| excludes_actions(s.read(cx), task_id))
        {
            return vec![];
        }
        if generation.is_some() && event.trigger == StepTrigger::Create && self.ended.contains(task_id) {
            return vec![];
        }
        if let Some(c) = self.copies.get_mut(task_id) {
            match c.pending.iter_mut().find(|p| p.event == event) {
                Some(p) => p.generation = generation.or(p.generation),
                None => {
                    let skip = match frozen_skip(c, &event) {
                        Ok(skip) => skip,
                        Err(e) => {
                            // Accords illisibles à l'arrivée : rien ne part seul, et il faut le dire.
                            let create = c.specs.iter().filter(|s| s.trigger == StepTrigger::Create);
                            return create.map(|s| (s.id.clone(), Err(Blocked::Storage(e.clone())))).collect();
                        }
                    };
                    c.pending.push(Pending { event, generation, skip });
                }
            }
        }
        self.advance(task_id, cx)
    }

    /// Fait avancer les événements en attente. U53-E02 : une création reçue sur une connexion qui
    /// n'est plus la courante est abandonnée ; ses étapes restantes se lancent à la main et la
    /// ligne le montre ([`StepView::no_attempt`] ou l'état réel).
    /// U53-E03 : une création liée à une connexion ne fait plus rien avancer dès que sa session
    /// n'est plus ouverte, et pour de bon ([`Self::creation_open`]). U53-E04 : une connexion
    /// changée l'invalide aussi pour de bon, et chaque départ suit la décision de l'affichage
    /// ([`CopyActions::awaits`]).
    fn advance(&mut self, task_id: &str, cx: &mut Context<Self>) -> Vec<(String, Result<String, Blocked>)> {
        if self.copies.get(task_id).is_some_and(|c| c.pending.iter().any(linked_creation))
            && !self.creation_open(task_id, cx)
            && let Some(c) = self.copies.get_mut(task_id)
        {
            c.pending.retain(|p| !linked_creation(p));
        }
        let Some(c) = self.copies.get_mut(task_id) else { return vec![] };
        if c.pending.iter().any(|p| p.generation.is_some()) {
            let now = crate::store::AgentsStore::global(cx).read(cx).connection_generation();
            if c.pending.iter().any(|p| p.generation.is_some_and(|g| g != now)) {
                // U53-E04 : invalidée pour de bon, hors des créations en attente.
                self.ended.insert(task_id.to_string());
            }
            c.pending.retain(|p| p.generation.is_none_or(|g| g == now));
        }
        c.hold_back();
        let events = c.pending.clone();
        let order: Vec<String> = start_order(&c.specs).into_iter().map(|s| s.id.clone()).collect();
        let mut results = Vec::new();
        for pending in events {
            let event = &pending.event;
            for id in &order {
                let Some(c) = self.copies.get(task_id) else { break };
                let Some(spec) = c.specs.iter().find(|s| &s.id == id).filter(|s| s.trigger == event.trigger) else { continue };
                if pending.skip.contains(id) {
                    // Toujours sans accord : le dire, comme la première fois.
                    if spec.trigger == StepTrigger::Create && c.ledger.approval_state(spec) != ApprovalState::Approved {
                        results.push((id.clone(), Err(Blocked::NeedsApproval)));
                    }
                    continue;
                }
                // U53-E04 : même décision que l'affichage ; une étape prête grâce à une autre
                // instance dit « aucune tentative » et ne part pas seule.
                if !c.awaits(spec, &pending) {
                    continue;
                }
                let result = self.start_one(task_id, id, event, cx);
                // U53-E05 : un départ refusé ne se rejoue pas seul plus tard ; la ligne le dit.
                if event.trigger == StepTrigger::Create
                    && matches!(result, Err(Blocked::Storage(_) | Blocked::NeedsApproval | Blocked::DefinitionChanged | Blocked::UnknownAction))
                    && let Some(p) = self.copies.get_mut(task_id).and_then(|c| c.pending.iter_mut().find(|p| p.event == *event))
                {
                    p.skip.insert(id.clone());
                }
                if !matches!(result, Err(Blocked::AlreadyHandled { .. })) {
                    results.push((id.clone(), result));
                }
            }
        }
        results
    }

    fn start_one(&mut self, task_id: &str, action_id: &str, event: &TriggerEvent, cx: &mut Context<Self>) -> Result<String, Blocked> {
        if crate::store::AgentsStore::try_global(cx).is_some_and(|s| excludes_actions(s.read(cx), task_id)) {
            return Err(Blocked::Unavailable(unavailable()));
        }
        let now = self.now();
        let Some(c) = self.copies.get_mut(task_id) else { return Err(Blocked::Unavailable(unavailable())) };
        if let Some(error) = &c.definition_error {
            return Err(Blocked::Unavailable(error.clone()));
        }
        let spec = c.specs.iter().find(|s| s.id == action_id).cloned().ok_or(Blocked::UnknownAction)?;
        // U53-E02 : un départ manuel d'une action « à la création » satisfait la création de
        // cette session, inscrite au journal sous le même verrou (toutes instances, même avant
        // l'arrivée de l'événement).
        let satisfies = (event.trigger == StepTrigger::Manual && spec.trigger == StepTrigger::Create).then(|| TriggerEvent::created(created_event_key(task_id)));
        // U53-E05 : avant qu'un départ d'ici ne remplace, au journal, la réussite d'une autre
        // instance. Le journal est lu à part : un départ refusé n'adopte rien de l'état d'une autre
        // instance. Illisible, il est dit par le départ lui-même.
        if event.trigger == StepTrigger::Manual
            && c.pending.iter().any(|p| p.event.trigger == StepTrigger::Create)
            && let Ok(fresh) = c.ledger.read_aside()
        {
            let known = std::mem::replace(&mut c.ledger.file, fresh);
            c.hold_back();
            c.ledger.file = known;
        }
        let begun = c.ledger.begin_also(&c.copy, &spec, &c.specs, event, satisfies.as_ref(), now);
        let record = match begun {
            Ok(record) => record,
            Err(blocked) => {
                if event.trigger == StepTrigger::Manual {
                    c.notice = Some(blocked.message());
                    cx.notify();
                }
                return Err(blocked);
            }
        };
        if event.trigger == StepTrigger::Manual {
            for pending in c.pending.iter_mut().filter(|p| p.event.trigger == StepTrigger::Close) {
                pending.skip.insert(spec.id.clone());
            }
        }
        c.notice = None;
        c.live.insert(record.run_id.clone(), String::new());
        let launch = LaunchRequest { run_id: record.run_id.clone(), copy: c.copy.clone(), action_id: spec.id.clone(), fingerprint: spec.fingerprint.clone() };
        let (tx, mut rx) = mpsc::unbounded();
        let started = self.host.start(launch, tx, cx);
        let run_id = record.run_id.clone();
        let task = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let started = started.await;
            let go = this.update(cx, |t, cx| t.on_started(&task, &run_id, started, cx)).unwrap_or(false);
            if !go {
                return;
            }
            while let Some(event) = rx.next().await {
                let more = this.update(cx, |t, cx| t.on_host_event(&task, &run_id, event, cx)).unwrap_or(false);
                if !more {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
        Ok(record.run_id)
    }

    fn on_started(&mut self, task_id: &str, run_id: &str, started: Result<Started, String>, cx: &mut Context<Self>) -> bool {
        let now = self.now();
        let Some(c) = self.copies.get_mut(task_id) else { return false };
        let go = match started {
            Ok(s) => {
                if let Err(e) = c.ledger.mark_running(run_id, s.pid, s.marker) {
                    c.notice = Some(e);
                }
                true
            }
            Err(reason) => {
                if let Err(e) = c.ledger.refuse(run_id, &reason, now) {
                    c.notice = Some(e);
                } else {
                    c.notice = Some(reason);
                }
                c.live.remove(run_id);
                false
            }
        };
        cx.notify();
        if !go {
            self.wake_waiters(task_id);
        }
        go
    }

    fn on_host_event(&mut self, task_id: &str, run_id: &str, event: HostEvent, cx: &mut Context<Self>) -> bool {
        let now = self.now();
        let Some(c) = self.copies.get_mut(task_id) else { return false };
        match event {
            HostEvent::Output(text) => {
                let live = c.live.entry(run_id.to_string()).or_default();
                live.push_str(&text);
                if live.len() > LIVE_KEEP {
                    *live = bounded_tail(live, LIVE_KEEP).0;
                }
                cx.notify();
                true
            }
            HostEvent::Finished(finish) => {
                if let Err(e) = c.ledger.finish(run_id, finish, now) {
                    c.notice = Some(e);
                }
                c.live.remove(run_id);
                self.wake_waiters(task_id);
                // Les dépendants d'un événement automatique peuvent partir ; un journal occupé
                // ou illisible à ce moment est dit.
                let refused = self.advance(task_id, cx).into_iter().find_map(|(_, r)| r.err().filter(|b| matches!(b, Blocked::Storage(_))));
                if let (Some(blocked), Some(c)) = (refused, self.copies.get_mut(task_id)) {
                    c.notice = Some(blocked.message());
                }
                cx.notify();
                false
            }
        }
    }

    fn wake_waiters(&mut self, task_id: &str) {
        if let Some(c) = self.copies.get_mut(task_id) {
            for w in c.waiters.drain(..) {
                let _ = w.send(());
            }
        }
    }

    /// Arrêt ciblé : l'enfant détenu de cette exécution, ou un processus retrouvé après
    /// revérification de son identité. Jamais un autre processus.
    pub fn stop(&mut self, task_id: &str, run_id: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let now = self.now();
        let Some(c) = self.copies.get_mut(task_id) else { return Err(unavailable()) };
        let Some(run) = c.ledger.file().runs.iter().find(|r| r.run_id == run_id && r.copy == c.copy).cloned() else {
            return Err(tr("This run is not part of this copy.", "Cette exécution n’appartient pas à cette copie.").into());
        };
        let result = match run.state {
            RunState::Starting | RunState::Running if run.owner == c.ledger.owner() => {
                if self.host.stop(run_id) {
                    Ok(())
                } else {
                    Err(tr("This process is no longer held by Inser.", "Ce processus n’est plus détenu par Inser.").into())
                }
            }
            RunState::Found => match (run.pid, run.marker) {
                (Some(pid), Some(marker)) => self.host.stop_found(pid, marker).and_then(|_| c.ledger.found_stopped(run_id, now).map(|_| ())),
                _ => Err(tr("This process cannot be identified.", "Ce processus ne peut pas être identifié.").into()),
            },
            _ => Err(tr("This run is not running.", "Cette exécution n’est pas en cours.").into()),
        };
        self.set_notice(task_id, result.as_ref().err().cloned(), cx);
        result
    }

    /// L'utilisateur a vérifié une exécution à l'issue inconnue.
    pub fn acknowledge(&mut self, task_id: &str, run_id: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let now = self.now();
        let Some(c) = self.copies.get_mut(task_id) else { return Err(unavailable()) };
        let result = c.ledger.acknowledge(run_id, now).map(|_| ());
        cx.notify();
        result
    }

    /// Interface pour US21 : ce qui retient la libération de la copie de la session.
    pub fn close_readiness(&self, task_id: &str) -> Option<CloseReadiness> {
        self.copies.get(task_id).map(|c| c.ledger.close_readiness(&c.copy, &c.specs))
    }

    /// Fermeture sécurisée : arrête les seuls enfants lancés depuis cette session (`live`), attend
    /// leur fin (`wait_ms` au plus), puis rend l'état de fermeture. U53-E02 : jamais ceux d'une
    /// autre session de la même racine (sur place, même dossier), même dans cette instance. Un
    /// nettoyage interrompu garde le dossier ; rien n'est supprimé ici.
    pub fn close(&mut self, task_id: &str, wait_ms: u64, cx: &mut Context<Self>) -> Task<Option<CloseReadiness>> {
        let Some(c) = self.copies.get_mut(task_id) else { return Task::ready(None) };
        let mut mine: Vec<String> = c.live.keys().cloned().collect();
        mine.sort();
        c.pending.clear();
        let mut waits = Vec::new();
        for run_id in &mine {
            let (tx, rx) = futures::channel::oneshot::channel();
            c.waiters.push(tx);
            waits.push(rx);
            self.host.stop(run_id);
        }
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            if !waits.is_empty() {
                let timer = cx.background_executor().timer(std::time::Duration::from_millis(wait_ms));
                let all = futures::future::join_all(waits);
                futures::future::select(Box::pin(all), Box::pin(timer)).await;
            }
            this.update(cx, |t, _| t.close_readiness(&task_id)).ok().flatten()
        })
    }

    /// US21 · Avant de libérer la copie : ouvre la session si besoin, déclenche ses nettoyages
    /// approuvés (événement de fermeture [`close_event_key`], une fois par copie), attend la fin
    /// des nettoyages détenus (au plus leur durée maximale et la grâce d'arrêt), puis rend ce qui
    /// retient la copie. Rien n'est arrêté ni supprimé ici. `None` : aucune action connue pour la
    /// session (hôte indisponible, racines incertaines) — rien ne retient alors la copie.
    pub fn prepare_release(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<Option<CloseReadiness>> {
        let task_id = task_id.to_string();
        let opening = (!self.copies.contains_key(&task_id)).then(|| self.open_session(&task_id, cx));
        cx.spawn(async move |this, cx| {
            if let Some(opening) = opening
                && opening.await.is_err()
            {
                return None;
            }
            let bound = this
                .update(cx, |t, cx| {
                    t.trigger(&task_id, TriggerEvent::closed(close_event_key(&task_id)), cx);
                    t.cleanup_wait_ms(&task_id)
                })
                .ok()?;
            let timer = cx.background_executor().timer(std::time::Duration::from_millis(bound));
            let waiting = async {
                // Réveillé à chaque fin ; un nettoyage dépendant parti entre-temps est attendu aussi.
                while let Ok(Some(done)) = this.update(cx, |t, _| t.cleanup_waiter(&task_id)) {
                    let _ = done.await;
                }
            };
            futures::future::select(Box::pin(waiting), Box::pin(timer)).await;
            this.update(cx, |t, _| t.close_readiness(&task_id)).ok().flatten()
        })
    }

    /// Borne de l'attente des nettoyages : la plus longue durée maximale, plus la grâce d'arrêt.
    fn cleanup_wait_ms(&self, task_id: &str) -> u64 {
        let longest = self
            .copies
            .get(task_id)
            .map(|c| c.specs.iter().filter(|s| s.kind == StepKind::Cleanup).map(|s| s.timeout_secs).max().unwrap_or(0))
            .unwrap_or(0);
        longest.saturating_mul(1000).saturating_add(CLEANUP_GRACE_MS)
    }

    /// Un réveil à la prochaine fin, s'il reste un nettoyage détenu actif dans la copie.
    fn cleanup_waiter(&mut self, task_id: &str) -> Option<futures::channel::oneshot::Receiver<()>> {
        let c = self.copies.get_mut(task_id)?;
        let owner = c.ledger.owner().to_string();
        let busy = c.ledger.runs_of(&c.copy).iter().any(|r| r.kind == StepKind::Cleanup && r.owner == owner && matches!(r.state, RunState::Starting | RunState::Running));
        if !busy {
            return None;
        }
        let (tx, rx) = futures::channel::oneshot::channel();
        c.waiters.push(tx);
        Some(rx)
    }

    /// Oublie la vue d'une session (le journal reste).
    pub fn forget(&mut self, task_id: &str, cx: &mut Context<Self>) {
        self.copies.remove(task_id);
        self.panels.remove(task_id);
        self.created_copies.remove(task_id);
        cx.notify();
    }
}

/// L'hôte réel (`inser-core`) et son installation par l'application.
pub mod core_host;
pub use core_host::{CoreActionHost, install_core_host};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod release_guard_tests;
#[cfg(test)]
pub(crate) mod created_tests;

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod script_removal {
    use super::*;

    fn manual_run() -> ActionSpec {
        ActionSpec {
            id: "preuve-un".into(),
            label: "Preuve".into(),
            kind: StepKind::Run,
            trigger: StepTrigger::Manual,
            depends_on: vec![],
            fingerprint: "preuve".into(),
            command: vec!["touch".into(), "temoin-inactif.txt".into()],
            cwd: ".".into(),
            timeout_secs: 60,
        }
    }

    #[test]
    fn project_script_removal_excludes_a_concurrent_start_not_a_finish() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::dir(dir.path());
        let mut ledger = ActionLedger::open(storage.clone(), "project", "owner").unwrap();
        let run = manual_run();
        let specs = std::slice::from_ref(&run);
        ledger.approve(&run, 1).unwrap();
        let busy = ledger.begin("copy-a", &run, specs, &TriggerEvent::manual("first"), 2).unwrap();
        let other = Storage::dir(dir.path());
        let guard = other.guard(&format!("{}.manual", ledger_key("project"))).unwrap().unwrap();
        let start = ledger.begin("copy-b", &run, specs, &TriggerEvent::manual("new"), 3);
        assert!(matches!(start, Err(Blocked::Storage(_))));
        assert!(ledger.runs_of("copy-b").is_empty());
        assert!(ledger.refuse(&busy.run_id, "nothing started", 4).unwrap());
        drop(guard);
        assert!(ledger.begin("copy-b", &run, specs, &TriggerEvent::manual("new"), 5).is_ok());
    }

    #[test]
    fn project_script_removal_requires_an_idle_run_in_the_same_copy_and_keeps_approvals() {
        use inser_core::backend::project_actions::manual::ScriptFile;
        let project = tempfile::tempdir().unwrap();
        let copy = tempfile::tempdir().unwrap();
        let profile = tempfile::tempdir().unwrap();
        let storage = Storage::dir(profile.path());
        let open = || ScriptFile::open(project.path(), copy.path(), true).unwrap();
        let run = manual_run();
        open().add(&run.id, "touch", &run.command[1..]).unwrap();
        let file = open();
        let (root, folder) = file.ledger_roots().unwrap();
        let key = ledger_key(&root);
        let original = std::fs::read(copy.path().join(".inser/actions.json")).unwrap();
        let remove = || ActionLedger::remove_script(&storage, &file, &run.id);
        assert!(ActionLedger::remove_script(&Storage::memory(), &file, &run.id).is_err());
        let guard = ActionLedger::manual_guard(&storage, &key).unwrap();
        assert!(remove().is_err());
        drop(guard);
        storage.set(&key, "{").unwrap();
        assert!(remove().is_err());
        assert_eq!(storage.get(&key).as_deref(), Some("{"));
        storage.set_json(&key, &LedgerFile::empty(&root)).unwrap();
        let mut ledger = ActionLedger::open(storage.clone(), &root, "owner").unwrap();
        ledger.approve(&run, 1).unwrap();
        let specs = std::slice::from_ref(&run);
        let busy = ledger.begin(&folder, &run, specs, &TriggerEvent::manual("first"), 2).unwrap();
        assert!(remove().is_err());
        ledger.mark_running(&busy.run_id, None, None).unwrap();
        assert!(remove().is_err());
        let mut after = ActionLedger::open(storage.clone(), &root, "other").unwrap();
        after.reconcile(&|_, _| unreachable!()).unwrap();
        assert_eq!(after.last_run(&folder, &run.id).unwrap().state, RunState::ToVerify);
        assert!(remove().is_err());
        assert_eq!(std::fs::read(copy.path().join(".inser/actions.json")).unwrap(), original);
        after.acknowledge(&busy.run_id, 3).unwrap();
        after.begin("another-copy", &run, specs, &TriggerEvent::manual("elsewhere"), 4).unwrap();
        let before = storage.get(&key).unwrap();
        remove().unwrap();
        assert_eq!(storage.get(&key).unwrap(), before);
        assert_eq!(open().manual_runs().count(), 0);
        assert!(!copy.path().join("temoin-inactif.txt").exists());
    }
}
