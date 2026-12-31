//! Harness simulé (port de `harness/mock.ts` et de ses modules) : même contrat, aucune I/O.
//!
//! [`MockHarness`] implémente [`HarnessTransport`] : `HarnessClient::new(mock.clone())`. Un tour est
//! une liste d'étapes jouées par minuteries ; en mode `instant` (tests), les minuteries attendent
//! [`MockHarness::settle`] (toutes) ou [`MockHarness::step`] (une), dans leur ordre d'arrivée, et
//! un futur rendu par le mock qui attend une minuterie (connexion, installation, test MCP) fait
//! avancer l'horloge simulée de lui-même quand on l'attend. Hors `instant`, un fil de fond joue
//! les minuteries à leur échéance (divisée par `speed`).
//!
//! Choisi par le client par défaut hors de l'application, ou avec `INSER_HARNESS=mock` (voir
//! [`crate::harness::default_client`] et [`machine_options`]).

// Les `if` imbriqués suivent la forme du TypeScript d'origine, ligne à ligne.
#![allow(clippy::collapsible_if)]

pub mod activity;
pub mod compact;
pub mod files;
pub mod fixtures;
pub mod flags;
pub mod goals;
pub mod mission;
pub mod modules;
pub mod redact;
pub mod usage;
pub mod util;

mod engine_switch;
mod extensions;
mod flag_text;
pub mod history;
pub mod named;
mod machine;
mod memory;
mod policy;
mod origin;
mod plan_decision;
mod state;
pub mod steering;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use futures::FutureExt;
use parking_lot::{Condvar, Mutex, ReentrantMutex};
use serde_json::Value;

use super::client::{EventSink, HarnessEvent, HarnessFuture, HarnessTransport, Subscription, gated_sink};
use super::contract::{EngineMaintenance, Snapshot, Update};
use state::{Reply, State};

pub use activity::{ACTIVITY_PROVIDERS, OpenCodeRecord, activity_from_usage, default_open_code, local_activity_fixture, open_code_view, save_open_code};
pub use compact::{AfterCompaction, COMPACT_LOST, COMPACT_NOT_IDLE, COMPACT_REFUSED, CompactReply, MockCompaction, parse_compaction};
pub use files::{list_mock_dir, mock_folder, read_mock_file};
pub use fixtures::{DATA_DIR, EPOCH, MockRepo, instance_slug, mock_repos, simulated_digest};
pub use flags::{FLAG_SPECS, FlagSpec, MOCK_HARNESS_DOWN_KEY, MOCK_UNKNOWN_METHODS_KEY, MockDown, parse_harness_down, parse_unknown_methods};
pub use goals::{GoalMessage, GoalScenario, control_goal, goal_message, goal_scenario, goal_status_text, goal_turn_text, new_goal};
pub use mission::{LOST_ANSWER, MISSION, MockNode, PROTECTED_PATH, mission_nodes, solo};
pub use redact::{looks_secret, redact_command, redact_url};
pub use steering::{MockSteering, STEER_LOST, SteerReply, Steered, parse_steering};
pub use history::{MockTurnEdit, TURN_EDIT_LOST, TurnEditReply, TurnEdited, parse_turn_edit};
pub use state::{MockSubAgent, delegate_blocks, delegate_report, parse_flags_env};
pub use usage::usage_fixture;

/// Appelé après chaque écriture de `flags.json` simulé.
pub type FlagsFileHook = Arc<dyn Fn(&BTreeMap<String, bool>) + Send + Sync>;
/// Relu à chaque abonnement : le harness simulé ne répond plus.
pub type DownFn = Arc<dyn Fn() -> Option<MockDown> + Send + Sync>;
/// Une méthode remplacée (tests) : ses paramètres et le mock, pour déléguer à [`MockHarness::real_call`].
pub type Override = Arc<dyn Fn(Value, &MockHarness) -> HarnessFuture<Value> + Send + Sync>;

/// Options du harness simulé.
#[derive(Clone)]
pub struct MockOptions {
    /// Multiplicateur de vitesse (1 = rythme nominal, 4 = quatre fois plus vite).
    pub speed: f64,
    /// Tous les délais à 0 : pour les tests (attendre avec `settle()`).
    pub instant: bool,
    /// Graine du générateur : mêmes appels, mêmes données (défaut 42).
    pub seed: Option<u64>,
    /// Charger les dépôts et tâches de démonstration (défaut : oui).
    pub fixtures: bool,
    /// La tâche de démonstration en cours reprend son tour au premier abonnement (défaut : oui).
    pub live: bool,
    /// `flags.json` de la machine au démarrage du harness simulé.
    pub flags_file: Option<BTreeMap<String, bool>>,
    /// `TERMORCHARNESS_FLAGS` de la machine (`nom=on,nom=off`) : l'emporte sur le fichier.
    pub flags_env: Option<String>,
    /// Appelé après chaque écriture de `flags.json`.
    pub on_flags_file: Option<FlagsFileHook>,
    /// Méthodes que ce harness simulé ne connaît pas : « méthode inconnue : … ».
    pub unknown_methods: Vec<String>,
    /// Relu à chaque abonnement (et par `harness_diagnose`) : le harness simulé ne répond plus.
    pub down: Option<DownFn>,
    /// Un harness d'avant `engineSwitchProtocol` : `harness_status` ne l'annonce pas et
    /// `harness_send` ignore `engine` (`INSER_MOCK_NO_ENGINE_SWITCH=1`).
    pub no_engine_switch: bool,
    /// Les comptes de démonstration (`INSER_MOCK_ACCOUNTS`).
    pub accounts: fixtures::AccountsFixture,
    /// Le `rpcProtocol` annoncé par `harness_status` et les noms qui vont avec : 4 (orcharness)
    /// par défaut, 2 (termorcharness, le paquet de repli), `None` pour un harness d'avant
    /// l'annonce (`INSER_MOCK_RPC_PROTOCOL` : `4`, `2` ou `none`).
    pub rpc_protocol: Option<u32>,
    /// Le guidage du tour (`steerProtocol`, `harness_steer`) ; `None` par défaut : ni annoncé
    /// ni servi (`INSER_MOCK_STEER`, `INSER_MOCK_STEER_ENGINES`).
    pub steering: Option<MockSteering>,
    /// La décision sur un plan proposé (`planDecisionProtocol` 1, `harness_plan_decide`,
    /// `plan.proposed`), et l'inventaire `harness_methods` qui l'annonce ; absente par défaut
    /// (`INSER_MOCK_PLAN_DECISION=1`).
    pub plan_decision: bool,
    /// La réduction du contexte (`compactionProtocol`, `harness_compact`) ; `None` par défaut :
    /// ni annoncée ni servie (`INSER_MOCK_COMPACT`).
    pub compaction: Option<MockCompaction>,
    /// L'édition du sommet (`turnEditProtocol`, `harness_undo_turn`, `harness_redo_turn`) ;
    /// `None` par défaut : ni annoncée ni servie (`INSER_MOCK_TURN_EDIT`).
    pub turn_edit: Option<MockTurnEdit>,
    /// La mission pilotée de démonstration (DEV-INS-8) : le double posé sur `harness_mission_state`
    /// et `harness_mission_decide`, rattaché à la première tâche qui lit sa mission. `None` par
    /// défaut : ni annoncée ni servie (`INSER_MOCK_MISSION` : `operator` ou `kernel`).
    pub mission: Option<MockMission>,
    /// US90 · l'origine d'un message (`messageOriginProtocol` 1, `origin` des quatre méthodes,
    /// `Entry.origin`), comme le Kernel candidat ; absente par défaut : un hôte plus ancien qui
    /// ignore le champ (`INSER_MOCK_MESSAGE_ORIGIN=1`).
    pub message_origin: bool,
    /// La mémoire de démonstration : le drapeau allumé, trois notes gardées et une proposée dans un
    /// fil (`INSER_MOCK_MEMORY=1`).
    pub memory: bool,
    /// Les règles que ce double applique ; `None` : il se tait, comme un moteur d'avant elles.
    pub policy: Option<super::PolicyView>,
    /// Il lit celles du scénario (`INSER_MOCK_POLICY=1`, `INSER_POLICY_FILE`).
    pub policy_file: bool,
    /// Le drapeau des extensions allumé (`INSER_MOCK_EXTENSIONS=1`).
    pub extensions: bool,
}

/// Le double de mission de démonstration ([`MockOptions::mission`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockMission {
    /// Instantané listé (curseur, nœuds, actions) : [`mission::operator::MissionDouble::demo`].
    Operator,
    /// Vue projetée du Kernel 0.6.x : [`mission::kernel::KernelDouble::demo`].
    Kernel,
}

/// `INSER_MOCK_MISSION` : `operator` ou `kernel` ; absent ou autre valeur : aucun double.
pub fn parse_mission(raw: Option<&str>) -> Option<MockMission> {
    match raw.map(str::trim) {
        Some("operator") => Some(MockMission::Operator),
        Some("kernel") => Some(MockMission::Kernel),
        _ => None,
    }
}

impl Default for MockOptions {
    fn default() -> Self {
        Self {
            speed: 1.0,
            instant: false,
            seed: None,
            fixtures: true,
            live: true,
            flags_file: None,
            flags_env: None,
            on_flags_file: None,
            unknown_methods: vec![],
            down: None,
            no_engine_switch: false,
            accounts: fixtures::AccountsFixture::Default,
            rpc_protocol: Some(DEFAULT_RPC_PROTOCOL),
            steering: None,
            plan_decision: false,
            memory: false,
            extensions: false,
            policy: None,
            policy_file: false,
            compaction: None,
            turn_edit: None,
            mission: None,
            message_origin: false,
        }
    }
}

/// Le protocole que parle le harness simulé sans autre réglage : celui d'orcharness.
const DEFAULT_RPC_PROTOCOL: u32 = 4;

/// `INSER_MOCK_RPC_PROTOCOL` : `4` ou `2`, `none` pour ne rien annoncer ; absent ou illisible : 4.
pub fn parse_rpc_protocol(raw: Option<&str>) -> Option<u32> {
    match raw.map(str::trim) {
        Some("2") => Some(2),
        Some("none") => None,
        _ => Some(DEFAULT_RPC_PROTOCOL),
    }
}

impl MockOptions {
    /// Les options des tests : instantané, sans démonstration ni reprise.
    pub fn instant() -> Self {
        Self { instant: true, fixtures: false, live: false, ..Self::default() }
    }
}

struct Inner {
    state: Mutex<State>,
    cv: Condvar,
    /// Les livraisons aux abonnés, l'une après l'autre et dans l'ordre (réentrant : un abonné peut rappeler le mock).
    delivery: ReentrantMutex<()>,
    sinks: Mutex<Vec<(Arc<AtomicBool>, EventSink)>>,
    overrides: Mutex<HashMap<String, Override>>,
    calls: Mutex<Vec<(String, Value)>>,
    down: Mutex<Option<DownFn>>,
    instant: bool,
    speed: f64,
}

impl Inner {
    /// Agit sur l'état, puis livre ce qu'il a émis, hors du verrou de l'état.
    fn with_state<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let _turn = self.delivery.lock();
        let (result, out) = {
            let mut s = self.state.lock();
            s.advance_clock(0);
            let result = f(&mut s);
            (result, std::mem::take(&mut s.outbox))
        };
        self.cv.notify_all();
        self.deliver(out);
        result
    }

    fn deliver(&self, out: Vec<Update>) {
        if out.is_empty() {
            return;
        }
        let sinks: Vec<EventSink> = {
            let mut sinks = self.sinks.lock();
            sinks.retain(|(open, _)| open.load(Ordering::SeqCst));
            sinks.iter().map(|(_, s)| s.clone()).collect()
        };
        for update in out {
            for sink in &sinks {
                sink(HarnessEvent::Update(update.clone()));
            }
        }
    }

    /// Joue la minuterie suivante (harness instantané) ; `false` : aucune.
    fn step(&self) -> bool {
        self.with_state(|s| match s.timers.pop_first() {
            Some((_, timer)) => {
                (timer.job)(s);
                true
            }
            None => false,
        })
    }

    /// Joue les minuteries échues (fil de fond) ; rend la prochaine échéance.
    fn run_due(&self) -> Option<Instant> {
        loop {
            let now = Instant::now();
            let ran = self.with_state(|s| {
                let due = s.timers.iter().filter(|(_, t)| t.due.is_none_or(|d| d <= now)).min_by_key(|(id, t)| (t.due, **id)).map(|(id, _)| *id);
                match due.and_then(|id| s.timers.remove(&id)) {
                    Some(timer) => {
                        (timer.job)(s);
                        true
                    }
                    None => false,
                }
            });
            if !ran {
                return self.state.lock().timers.values().filter_map(|t| t.due).min();
            }
        }
    }

    fn down(&self) -> Option<MockDown> {
        self.down.lock().as_ref().and_then(|f| f())
    }
}

/// Le harness simulé : une poignée clonable sur le même état.
#[derive(Clone)]
pub struct MockHarness {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for MockHarness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MockHarness").field("instant", &self.inner.instant).finish()
    }
}

impl MockHarness {
    /// Un harness simulé ; des drapeaux illisibles (`flags_file`, `flags_env`) le font démarrer
    /// sur les défauts (voir [`MockHarness::try_new`] pour le refus).
    pub fn new(options: MockOptions) -> Self {
        Self::with_clock(options, None)
    }

    /// La machine de l'application date les événements à l'heure du système. Un scénario
    /// de test garde l'époque fixe et l'avancée virtuelle des minuteries.
    pub(super) fn with_clock(options: MockOptions, now: Option<fn() -> i64>) -> Self {
        match Self::try_with_clock(options.clone(), now) {
            Ok(mock) => mock,
            Err(_) => Self::try_with_clock(MockOptions { flags_file: None, flags_env: None, ..options }, now)
                .unwrap_or_else(|_| Self::try_with_clock(MockOptions::default(), now).expect("options par défaut valides")),
        }
    }

    /// Comme `new`, mais rend le refus d'un `flags.json` ou d'un `TERMORCHARNESS_FLAGS` illisible.
    pub fn try_new(options: MockOptions) -> Result<Self, String> {
        Self::try_with_clock(options, None)
    }

    fn try_with_clock(options: MockOptions, now: Option<fn() -> i64>) -> Result<Self, String> {
        let state = State::new(&options, now)?;
        let inner = Arc::new(Inner {
            state: Mutex::new(state),
            cv: Condvar::new(),
            delivery: ReentrantMutex::new(()),
            sinks: Mutex::new(vec![]),
            overrides: Mutex::new(HashMap::new()),
            calls: Mutex::new(vec![]),
            down: Mutex::new(options.down.clone()),
            instant: options.instant,
            speed: options.speed.max(0.01),
        });
        if !options.instant {
            spawn_clock(Arc::downgrade(&inner));
        }
        let mock = Self { inner };
        match options.mission {
            Some(MockMission::Operator) => mission::operator::MissionDouble::demo().install_demo(&mock),
            Some(MockMission::Kernel) => mission::kernel::KernelDouble::demo().install_demo(&mock),
            None => {}
        }
        Ok(mock)
    }

    pub fn is_instant(&self) -> bool {
        self.inner.instant
    }

    /// Joue une minuterie en attente (instantané) ; `false` : il n'y en avait pas.
    pub fn step(&self) -> bool {
        if self.inner.instant { self.inner.step() } else { false }
    }

    /// Attend que plus aucune minuterie ne soit en attente (tour fini ou en attente d'une carte).
    /// Instantané : les joue toutes, tout de suite, dans leur ordre d'arrivée.
    pub fn settle(&self) {
        if self.inner.instant {
            while self.inner.step() {}
            return;
        }
        while self.pending_timers() > 0 {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Le navigateur de quelqu'un termine la connexion en cours de ce compte.
    pub fn browser_answers(&self, engine: &str, account: &str) {
        self.inner.state.lock().browser_answers(&format!("{engine}:{account}"));
    }

    /// Minuteries en attente.
    pub fn pending_timers(&self) -> usize {
        self.inner.state.lock().timers.len()
    }

    /// Annule toutes les minuteries et oublie les abonnés.
    pub fn dispose(&self) {
        {
            let mut s = self.inner.state.lock();
            s.timers.clear();
            for rec in s.tasks.values_mut() {
                if let Some(run) = rec.run.as_mut() {
                    run.timer = None;
                }
            }
            s.installing = None;
            s.disposed = true;
        }
        self.inner.sinks.lock().clear();
        self.inner.cv.notify_all();
    }

    /// L'état courant, tel que `subscribe` le donnerait.
    pub fn snapshot(&self) -> Snapshot {
        self.inner.state.lock().snapshot()
    }

    /// Simule l'arrêt du daemon (`harnessLost`) : chaque abonné en est prévenu une fois, puis ne
    /// reçoit plus rien. Les données restent : un nouvel abonnement les retrouve.
    pub fn lose_harness(&self) {
        let _turn = self.inner.delivery.lock();
        let sinks: Vec<EventSink> = self.inner.sinks.lock().drain(..).map(|(_, s)| s).collect();
        for sink in sinks {
            sink(HarnessEvent::Lost);
        }
    }

    #[cfg(test)]
    pub(crate) fn emit_event(&self, event: HarnessEvent) {
        let _turn = self.inner.delivery.lock();
        let sinks: Vec<_> = self.inner.sinks.lock().iter().map(|(_, sink)| sink.clone()).collect();
        for sink in sinks {
            sink(event.clone());
        }
    }

    /// Remplace la panne simulée lue à chaque abonnement.
    pub fn set_down(&self, down: Option<MockDown>) {
        *self.inner.down.lock() = Some(Arc::new(move || down));
    }

    /// Le harness simulé sait (ou ne sait plus, comme une version plus ancienne remise en place)
    /// changer le moteur d'une session ouverte (`engineSwitchProtocol`).
    pub fn set_engine_switch(&self, on: bool) {
        self.inner.with_state(|s| s.engine_switch = on);
    }

    /// Le harness simulé est remplacé par un autre protocole (le paquet de repli remis en place,
    /// ou l'inverse) : `harness_status` et les noms qu'il écrit suivent dès l'appel suivant.
    pub fn set_rpc_protocol(&self, rpc_protocol: Option<u32>) {
        self.inner.with_state(|s| s.rpc_protocol = rpc_protocol);
    }

    /// Active, change ou retire le guidage simulé (une autre version de l'hôte remise en place) :
    /// `harness_status` et `harness_steer` suivent dès l'appel suivant.
    pub fn set_steering(&self, steering: Option<MockSteering>) {
        self.inner.with_state(|s| s.steering = steering);
    }

    /// Les consignes de guidage reçues par le moteur simulé, dans l'ordre.
    pub fn steered(&self) -> Vec<Steered> {
        self.inner.state.lock().steered.clone()
    }

    /// Le moteur a lu la dernière consigne de `task_id` : le journal le dit, sans rien pousser aux
    /// clients, comme les vrais harness.
    pub fn confirm_steer(&self, task_id: &str) {
        self.inner.with_state(|s| s.confirm_steer(task_id));
    }

    /// Active, change ou retire la réduction simulée : `harness_status` et `harness_compact`
    /// suivent dès l'appel suivant.
    pub fn set_compaction(&self, compaction: Option<MockCompaction>) {
        self.inner.with_state(|s| s.compaction = compaction);
    }

    /// Les sessions réduites par le moteur simulé, dans l'ordre (une entrée par réduction).
    pub fn compacted(&self) -> Vec<String> {
        self.inner.state.lock().compacted.clone()
    }

    /// Journalise un relevé `used` sur `size` du moteur de `task_id` (recette de la réduction).
    pub fn record_context(&self, task_id: &str, used: u64, size: u64) -> Result<(), String> {
        self.inner.with_state(|s| s.record_context(task_id, used, size))
    }

    /// Active, change ou retire l'édition du sommet simulée : `harness_status`, l'inventaire et
    /// les deux méthodes suivent dès l'appel suivant.
    pub fn set_turn_edit(&self, edit: Option<MockTurnEdit>) {
        self.inner.with_state(|s| s.turn_edit = edit);
    }

    /// Le double se déclare seul écrivain du fil. Propre à ce double : aucun hôte réel ne le dit.
    pub fn turn_edit_exclusive(&self) -> bool {
        self.inner.state.lock().turn_edit.is_some_and(|e| e.exclusive)
    }

    /// Les effets d'édition produits, dans l'ordre (un par appel au plus).
    pub fn turn_edits(&self) -> Vec<TurnEdited> {
        self.inner.state.lock().turn_edits.clone()
    }

    /// Le transcript tel que le harness simulé le tient (preuves d'ordre).
    pub fn transcript_of(&self, task_id: &str) -> Vec<super::contract::Entry> {
        self.inner.state.lock().tasks.get(task_id).map(|r| r.transcript.clone()).unwrap_or_default()
    }

    /// Les changements de fichiers tels que le harness simulé les tient (preuves d'empreinte).
    pub fn changes_of(&self, task_id: &str) -> Option<super::contract::Changes> {
        self.inner.state.lock().tasks.get(task_id).map(|r| r.changes.clone())
    }

    /// Modifie le programme simulé d'un moteur (mise à jour à confirmer, bloquée…).
    pub fn patch_program(&self, engine: &str, patch: impl FnOnce(&mut EngineMaintenance)) {
        self.inner.with_state(|s| s.patch_program(engine, patch));
    }

    /// Le `flags.json` simulé tel qu'il est maintenant.
    pub fn flags_file(&self) -> BTreeMap<String, bool> {
        self.inner.state.lock().flags_map()
    }

    /// Remplace une méthode (comme `mock.start = …` dans les tests TypeScript) ; `None` la rétablit.
    pub fn set_override(&self, method: &str, f: Option<Override>) {
        let mut overrides = self.inner.overrides.lock();
        match f {
            Some(f) => overrides.insert(method.into(), f),
            None => overrides.remove(method),
        };
    }

    /// Le prochain tour ouvert demandera une approbation avant chaque cellule de code, en Auto.
    #[cfg(test)]
    pub(crate) fn confirm_next(&self) {
        self.inner.state.lock().confirm_next = true;
    }

    /// Les appels reçus, dans l'ordre (méthode, paramètres).
    pub fn calls(&self) -> Vec<(String, Value)> {
        self.inner.calls.lock().clone()
    }

    /// Les paramètres des appels à `method`.
    pub fn calls_to(&self, method: &str) -> Vec<Value> {
        self.inner.calls.lock().iter().filter(|(m, _)| m == method).map(|(_, p)| p.clone()).collect()
    }

    pub fn clear_calls(&self) {
        self.inner.calls.lock().clear();
    }

    /// La méthode telle que le mock la sert, sans remplacement.
    pub fn real_call(&self, method: &str, params: Value) -> HarnessFuture<Value> {
        if method == super::client::inser_methods::DIAGNOSE {
            let diagnosis = machine::diagnose(self.inner.down());
            return futures::future::ready(Ok(state::to_value(&diagnosis))).boxed();
        }
        let reply = self.inner.with_state(|s| dispatch(s, method, &params));
        match reply {
            Err(e) => futures::future::ready(Err(e)).boxed(),
            Ok(Reply::Now(v)) => futures::future::ready(Ok(v)).boxed(),
            Ok(Reply::Later(rx)) => {
                let inner = self.inner.clone();
                async move {
                    let mut rx = rx;
                    loop {
                        match rx.try_recv() {
                            Ok(Some(result)) => return result,
                            Err(_) => return Err("le harness simulé n'a pas répondu".into()),
                            Ok(None) => {}
                        }
                        // Instantané : attendre fait avancer l'horloge simulée.
                        if !(inner.instant && inner.step()) {
                            return rx.await.unwrap_or_else(|_| Err("le harness simulé n'a pas répondu".into()));
                        }
                    }
                }
                .boxed()
            }
        }
    }

    /// Bloque jusqu'au résultat d'un futur du mock (tests, exemples hors GPUI).
    pub fn block_on<T>(fut: HarnessFuture<T>) -> Result<T, String> {
        futures::executor::block_on(fut)
    }
}

impl HarnessTransport for MockHarness {
    fn relay(&self, method: &str, params: Value, to: inser_core::harness::RelayAccount) -> HarnessFuture<Value> {
        if !to.matches(method, &params) {
            return Box::pin(async { Err(inser_core::harness::account_refusal().into()) });
        }
        self.call(method, params)
    }

    fn call(&self, method: &str, params: Value) -> HarnessFuture<Value> {
        // Une justification de refus ne doit pas rester dans l'historique du simulateur.
        let logged = if method == "harness_answer" && params.get("note").is_some() {
            serde_json::json!({"cardId":params["cardId"],"decision":params["decision"],"scope":params["scope"]})
        } else {
            params.clone()
        };
        self.inner.calls.lock().push((method.to_string(), logged));
        let replaced = self.inner.overrides.lock().get(method).cloned();
        match replaced {
            Some(f) => f(params, self),
            None => self.real_call(method, params),
        }
    }

    fn subscribe(&self, sink: EventSink) -> HarnessFuture<Subscription> {
        if let Some(down) = self.inner.down() {
            let reason = machine::down_reason(down).to_string();
            // Le temps d'un lancement qui échoue : de quoi voir « Nouvel essai… ».
            let wait = (!self.inner.instant).then(|| Duration::from_secs_f64(0.6 / self.inner.speed));
            return async move {
                if let Some(d) = wait {
                    smol::Timer::after(d).await;
                }
                Err(reason)
            }
            .boxed();
        }
        let (sink, open) = gated_sink(sink);
        let snapshot = {
            let _turn = self.inner.delivery.lock();
            let snapshot = self.inner.state.lock().snapshot();
            self.inner.sinks.lock().push((open.clone(), sink));
            snapshot
        };
        self.inner.with_state(|s| s.go_live());
        futures::future::ready(Ok(Subscription::new(snapshot, open))).boxed()
    }

    fn as_mock(&self) -> Option<&MockHarness> {
        Some(self)
    }
}

/// Le fil de fond qui joue les minuteries d'un harness simulé non instantané ; il s'arrête avec lui.
fn spawn_clock(weak: Weak<Inner>) {
    let spawned = std::thread::Builder::new().name("inser-mock-harness".into()).spawn(move || {
        loop {
            let Some(inner) = weak.upgrade() else { return };
            if inner.state.lock().disposed {
                return;
            }
            let next = inner.run_due();
            let mut s = inner.state.lock();
            if s.disposed {
                return;
            }
            let wait = next.map_or(Duration::from_millis(200), |d| d.saturating_duration_since(Instant::now())).min(Duration::from_millis(200));
            if !wait.is_zero() {
                inner.cv.wait_for(&mut s, wait);
            }
        }
    });
    // Sans fil, les tours restent en attente : le harness simulé répond quand même aux appels.
    drop(spawned);
}

/// Les options de la machine simulée (`machineFlags` d'index.ts) : `flags.json` gardé dans le
/// stockage du mode Agents (clé `inser.mock.flags.json`), `TERMORCHARNESS_FLAGS` simulé par
/// `INSER_MOCK_TERMORCHARNESS_FLAGS`, méthodes inconnues par `INSER_MOCK_UNKNOWN_METHODS`, panne par
/// `INSER_MOCK_HARNESS_DOWN` (relue à chaque abonnement), comptes de démonstration par
/// `INSER_MOCK_ACCOUNTS` (`single`, `two-claude`, `claude-unavailable`), protocole par
/// `INSER_MOCK_RPC_PROTOCOL` (`4`, `2`, `none`), guidage par `INSER_MOCK_STEER` et
/// `INSER_MOCK_STEER_ENGINES` ([`parse_steering`]). Décision sur un plan par `INSER_MOCK_PLAN_DECISION=1`.
/// Édition du sommet avec `INSER_MOCK_TURN_EDIT`. Mission pilotée de démonstration avec
/// `INSER_MOCK_MISSION` (`operator`, `kernel` : [`parse_mission`]). Origine d'un message avec
/// `INSER_MOCK_MESSAGE_ORIGIN=1`. Mémoire de démonstration avec `INSER_MOCK_MEMORY=1`,
/// extensions allumées avec `INSER_MOCK_EXTENSIONS=1`, règles d'une organisation avec
/// `INSER_MOCK_POLICY=1`.
pub fn machine_options(storage: &crate::persist::Storage) -> MockOptions {
    const FLAGS_FILE_KEY: &str = "inser.mock.flags.json";
    let flags_file: Option<BTreeMap<String, bool>> = serde_json::from_value(storage.get_json(FLAGS_FILE_KEY)).ok();
    let writer = storage.clone();
    let options = MockOptions {
        flags_file,
        flags_env: std::env::var("INSER_MOCK_TERMORCHARNESS_FLAGS").ok(),
        unknown_methods: parse_unknown_methods(std::env::var("INSER_MOCK_UNKNOWN_METHODS").ok().as_deref()),
        down: Some(Arc::new(|| parse_harness_down(std::env::var("INSER_MOCK_HARNESS_DOWN").ok().as_deref()))),
        no_engine_switch: std::env::var("INSER_MOCK_NO_ENGINE_SWITCH").is_ok_and(|v| v == "1"),
        accounts: fixtures::AccountsFixture::parse(std::env::var("INSER_MOCK_ACCOUNTS").ok().as_deref()),
        rpc_protocol: parse_rpc_protocol(std::env::var("INSER_MOCK_RPC_PROTOCOL").ok().as_deref()),
        steering: parse_steering(
            std::env::var("INSER_MOCK_STEER").ok().as_deref(),
            std::env::var("INSER_MOCK_STEER_ENGINES").ok().as_deref(),
        ),
        plan_decision: std::env::var("INSER_MOCK_PLAN_DECISION").is_ok_and(|v| v == "1"),
        memory: std::env::var("INSER_MOCK_MEMORY").is_ok_and(|v| v == "1"),
        extensions: std::env::var("INSER_MOCK_EXTENSIONS").is_ok_and(|v| v == "1"),
        policy_file: std::env::var("INSER_MOCK_POLICY").is_ok_and(|v| v == "1"),
        compaction: parse_compaction(std::env::var("INSER_MOCK_COMPACT").ok().as_deref()),
        turn_edit: parse_turn_edit(std::env::var("INSER_MOCK_TURN_EDIT").ok().as_deref()),
        mission: parse_mission(std::env::var("INSER_MOCK_MISSION").ok().as_deref()),
        message_origin: std::env::var("INSER_MOCK_MESSAGE_ORIGIN").is_ok_and(|v| v == "1"),
        on_flags_file: Some(Arc::new(move |file: &BTreeMap<String, bool>| {
            // Stockage indisponible : le fichier simulé ne vit que le temps de la fenêtre.
            let _ = writer.set_json(FLAGS_FILE_KEY, file);
        })),
        ..MockOptions::default()
    };
    match State::new(&options, None) {
        Ok(_) => options,
        // Un fichier ou une variable simulés illisibles : la machine repart des défauts.
        Err(_) => MockOptions { flags_file: None, flags_env: None, ..options },
    }
}

/// Une méthode du contrat servie par le harness simulé.
fn dispatch(s: &mut State, method: &str, params: &Value) -> Result<Reply, String> {
    use state::parse;
    let now = |r: Result<Value, String>| r.map(Reply::Now);
    let task_id = || params.get("taskId").and_then(Value::as_str).unwrap_or_default().to_string();
    match method {
        "harness_start" => {
            s.policy_admits(params["engine"].as_str(), params["permissionMode"].as_str())?;
            now(s.start(params))
        }
        "harness_send" => {
            let engine = s.task(&task_id()).ok().map(|rec| rec.view.engine.clone());
            s.policy_admits(params["engine"].as_str().or(engine.as_deref()), params["permissionMode"].as_str())?;
            now(s.send(params))
        }
        "harness_policy" => now(s.policy_view()),
        "harness_audit" => now(s.audit_page(params)),
        "harness_audit_note" => now(s.audit_note(params)),
        "harness_answer" => now(s.answer(params)),
        "harness_card_payload" => now(s.card_payload(params)),
        "harness_answer_question" => now(s.answer_question(params)),
        // Aucun arrêt simulé ne laisse de question : les tests en posent une.
        "harness_question_left" => Ok(Reply::Now(Value::Null)),
        "harness_interrupt" => now(s.interrupt(&task_id()).map(Value::Bool)),
        "harness_stop" => now(s.stop(&task_id()).map(Value::Bool)),
        "harness_close" => now(s.close(&task_id()).map(|_| Value::Null)),
        "harness_delete" => now(s.delete(&task_id()).map(|_| Value::Null)),
        "harness_resume" => now(s.resume(params)),
        "harness_fork_task" => now(s.fork_task(params)),
        "harness_apply_changes" => now(s.apply_changes(&task_id())),
        "harness_restore_checkpoint" => now(s.restore_checkpoint(params)),
        "harness_publish_changes" => now(s.publish_changes(params)),
        "harness_rebase_task" => now(s.rebase_task(params)),
        "harness_plan_assembly" => now(s.plan_assembly(params)),
        "harness_goal_set" => now(s.goal_set(params)),
        "harness_goal_get" => Ok(Reply::Now(s.goal_get(&task_id()))),
        "harness_goal_control" => now(s.goal_control(params)),
        "harness_journal" => now(s.journal(params)),
        "harness_folder_kind" => {
            Ok(Reply::Now(s.folder_kind(params.get("folder").and_then(Value::as_str).unwrap_or_default())))
        }
        "harness_status" | super::client::inser_methods::TRUST_STATUS => Ok(Reply::Now(s.harness_status())),
        "harness_kernels" => now(s.kernels()),
        "harness_session_folder" => now(s.session_folder(&task_id())),
        "harness_transcript" => now(s.task(&task_id()).map(|r| state::to_value(&r.transcript))),
        "harness_changes" => now(s.task(&task_id()).map(|r| state::to_value(&r.changes))),
        "harness_list_dir" => now(s.list_dir(params)),
        "harness_read_file" => now(s.read_file(params)),
        "harness_engines" => Ok(Reply::Now(s.engines_list())),
        "harness_models" => now(s.models_of(params)),
        "harness_engine_accounts" => now(s.engine_accounts(params)),
        "harness_engine_account_add" => {
            let call: super::contract::AccountAddCall = parse(params)?;
            now(s.add_engine_account(&call.engine, &call.name).map(|a| state::to_value(&a)))
        }
        "harness_engine_account_rename" => {
            let call: super::contract::AccountRenameCall = parse(params)?;
            now(s.rename_engine_account(&call.engine, &call.account, &call.name).map(|a| state::to_value(&a)))
        }
        "harness_engine_account_remove" => {
            let call: super::contract::AccountRemoveCall = parse(params)?;
            now(s.remove_engine_account(&call.engine, &call.account).map(|_| Value::Null))
        }
        "harness_account" => now(s.account(params)),
        "harness_login" => s.login(params),
        "harness_login_url" => now(s.login_url(params)),
        "harness_login_cancel" => now(s.login_cancel(params)),
        "harness_logout" => now(s.logout(params)),
        "harness_engine_maintenance" => now(s.engine_maintenance(params)),
        "harness_engine_install" => s.install_engine(params),
        "harness_install_cancel" => Ok(Reply::Now(s.cancel_install())),
        "harness_engine_update" => now(s.update_engine(params)),
        "harness_provider_instances" => Ok(Reply::Now(state::to_value(&s.instance_views()))),
        "harness_provider_instance_add" => now(s.add_provider_instance(params)),
        "harness_provider_instance_update" => now(s.update_provider_instance(params)),
        "harness_provider_instance_remove" => now(s.remove_provider_instance(params)),
        "harness_provider_endpoint_add" => now(s.add_provider_endpoint(params)),
        "harness_mcp_servers" => Ok(Reply::Now(s.mcp_servers(params))),
        "harness_mcp_add" => now(s.add_mcp_server(params)),
        "harness_mcp_remove" => now(s.remove_mcp_server(params)),
        "harness_mcp_enable" => now(s.enable_mcp_server(params)),
        "harness_mcp_probe" => s.probe_mcp_server(params),
        "harness_engine_places" => Ok(Reply::Now(state::to_value(&s.places_view()))),
        "harness_set_engine_limit" => now(s.set_engine_limit(params)),
        "harness_budget_pool" => now(s.budget_pool(params)),
        "harness_budget_set" => now(s.set_budget(params)),
        "harness_trusted_projects" => Ok(Reply::Now(s.trusted_projects())),
        "harness_project_trust" => now(s.project_trust(params)),
        "harness_trust_project" => now(s.trust_project(params)),
        "harness_distrust_project" => now(s.distrust_project(params)),
        "harness_memory" => Ok(Reply::Now(s.memory_view())),
        "harness_memory_add" => now(s.memory_add(params)),
        "harness_memory_decide" => now(s.memory_decide(params)),
        "harness_memory_forget" => now(s.memory_forget(params)),
        "harness_memory_resume" => now(s.memory_resume(params)),
        "harness_extensions" => now(s.extension_list()),
        "harness_extension_review" => now(s.extension_review(params)),
        "harness_extension_install" => now(s.extension_install(params)),
        "harness_extension_set" => now(s.extension_set(params)),
        "harness_extension_remove" => now(s.extension_remove(params)),
        "harness_extension_hook" => now(s.extension_hook(params)),
        "harness_catalog" => Ok(Reply::Now(s.folder_catalog(params))),
        "harness_flags" => Ok(Reply::Now(state::to_value(&s.flags()))),
        "harness_flag_set" => now(s.set_flag(params)),
        "harness_flags_file_set" => now(s.set_flag_file(params)),
        "harness_quota_fallbacks" => now(s.quota_fallbacks()),
        "harness_quota_fallbacks_save" => now(s.save_quota_fallbacks(params)),
        "harness_schedules" => now(s.schedules()),
        "harness_schedules_save" => now(s.save_schedules(params)),
        "harness_secret_identities" => now(s.secret_identities()),
        "harness_secret_identities_save" => now(s.save_secret_identities(params)),
        "harness_secret_value_set" => now(s.set_secret_value(params)),
        "harness_secret_value_remove" => now(s.remove_secret_value(params)),
        "harness_usage_summary" => now(s.usage_summary(params)),
        "harness_activity" => now(s.activity(params)),
        "local_activity" => now(s.local_activity(params)),
        "bash_activity" => {
            let call: super::client::LocalActivityCall = parse(params)?;
            Ok(Reply::Now(state::to_value(&activity::bash_activity_fixture(call.since_ms, call.until_ms))))
        }
        "harness_opencode_settings" => now(s.opencode_settings()),
        "harness_opencode_settings_save" => now(s.save_opencode_settings(params)),
        "harness_steer" => now(s.steer(params)),
        super::client::inser_methods::METHODS => now(s.served_methods()),
        // Seulement avec `MockOptions::plan_decision` : sinon « méthode inconnue ».
        "harness_plan_decide" => now(s.plan_decide(params)),
        "harness_compact" => now(s.compact(params)),
        "harness_undo_turn" => now(s.undo_turn(params)),
        "harness_redo_turn" => now(s.redo_turn(params)),
        other => Err(format!("méthode inconnue : {other}")),
    }
}
