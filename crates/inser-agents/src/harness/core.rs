//! Le vrai harness (port de `harness/tauri.ts`) : le daemon `--stdio` que
//! `inser-core` lance depuis le paquet installé. Chaque méthode est un appel `harness_*` du
//! contrat, ses paramètres tels quels ; les commandes propres à inser (drapeaux dans
//! `flags.json`, historiques locaux, diagnostic) passent par leurs fonctions d'`inser-core`.

use std::sync::Arc;

use futures::FutureExt;
use inser_core::Core;
pub use inser_core::harness::{
    Applied, BASH_PROGRAM, Channel, HarnessKind, Launched, NO_PACKAGE, NO_RELEASE, Phase, Recovery, ReleaseInfo, Rollback, TARGET,
    UpdateStatus,
};
pub use inser_core::harness::dev_link::{BuildState, DevBuild, DevRunning, DevStatus, HarnessSource, PreparedSource, Trouble};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::client::{
    EventSink, HarnessEvent, HarnessFuture, HarnessTransport, Subscription, inser_methods,
};
use super::contract::Snapshot;

/// Ce que la fenêtre montre du harness de la machine (`harness_package`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessPackage {
    /// Version du contrat du paquet, distincte de celle du processus de session.
    #[serde(default, rename = "packageRpc")]
    pub package_rpc: Option<u64>,
    #[serde(default)]
    pub recovery: Option<Recovery>,
    /// Le nom du paquet : « termorcharness », ou celui d'un paquet tiers (« Termorcharness »).
    #[serde(default)]
    pub name: Option<String>,
    /// `0.2.3+abcdef0`, ce que le daemon répond à `server_version`.
    pub build: String,
    /// `local` (INSER_HARNESS_PACKAGE), `installé`, `catalogue`, `épinglé`, `tiers` (installé à la main).
    pub source: String,
    /// Diagnostic complet, par exemple la reprise du dernier paquet fonctionnel.
    #[serde(default)]
    pub warning: Option<String>,
    pub running: bool,
    /// Une version plus récente, installée depuis le démarrage du daemon : prise au prochain.
    #[serde(default)]
    pub pending: Option<String>,
    /// Le harness qui tourne : Kernel ou Bash.
    #[serde(default)]
    pub kind: HarnessKind,
    /// Ce que le daemon annonce dans `harness_status.version` (`orcharness-bash 0.2.0`).
    #[serde(default)]
    pub daemon: Option<String>,
    /// Bash était choisi, le Kernel tourne à sa place : la raison.
    #[serde(default)]
    pub notice: Option<String>,
    /// Le paquet épingle `bin/orcharness-bash` : le choix Bash est offert.
    #[serde(default)]
    pub bash: bool,
}

/// Ce qu'a donné une recherche de mise à jour (`harness_package_update`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum HarnessUpdate {
    Local,
    UpToDate,
    Unconfirmed { reason: String },
    Pending { build: String },
}

fn to_value<T: Serialize>(v: T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| e.to_string())
}

fn from_value<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, String> {
    serde_json::from_value(v).map_err(|e| inser_core::tr_format!("Could not read the harness response: {e}", "réponse illisible du harness : {e}"))
}

/// Les extensions de Bash n’entrent pas dans TaskView, partagé avec le Kernel.
fn bound_subscription(value: Value, open: Arc<std::sync::atomic::AtomicBool>) -> Result<Subscription, String> {
    let revisions = value["tasks"].as_array().into_iter().flatten().filter_map(|task| {
        Some((task["taskId"].as_str()?.to_owned(), task["conversationHistoryRevision"].as_u64()?))
    }).collect();
    let mut subscription = Subscription::new(from_value(value)?, open);
    subscription.conversation_revisions = revisions;
    Ok(subscription)
}

#[test]
fn bash_conversation_abonnement_ferme_et_notification_gardent_les_revisions() {
    let task = |id: &str| serde_json::json!({
        "taskId":id, "repo":"/projet", "engine":"claude-bash", "instance":"claude-bash", "state":"closed"
    });
    let mut current = task("desk-a");
    current["conversationHistoryRevision"] = 0.into();
    let raw = serde_json::json!({"tasks":[current, task("desk-b")]});
    let sub = bound_subscription(raw, Arc::new(std::sync::atomic::AtomicBool::new(true))).unwrap();
    assert_eq!(sub.conversation_revisions.get("desk-a"), Some(&0));
    assert!(!sub.conversation_revisions.contains_key("desk-b"));
    let event = HarnessEvent::from_value(serde_json::json!({
        "type":"transcriptChanged","taskId":"desk-a","seq":87,"turn":3,"reverted":true,"conversationHistoryRevision":1
    })).unwrap();
    assert!(matches!(event, HarnessEvent::ConversationChanged {
        update: super::contract::Update::TranscriptChanged { seq: 87, turn: 3, .. }, revision: 1
    }));
}

/// Lance `f` sur le runtime de `Core` et rend son résultat (une tâche abandonnée devient une erreur).
fn on_runtime<T, F>(core: &Arc<Core>, f: impl FnOnce(Arc<Core>) -> F) -> HarnessFuture<T>
where
    T: Send + 'static,
    F: std::future::Future<Output = Result<T, String>> + Send + 'static,
{
    let handle = core.runtime().spawn(f(core.clone()));
    async move { handle.await.map_err(|e| e.to_string())? }.boxed()
}

/// Lit le paquet du service sans rattachement. En mode lié, démarre le daemon au besoin.
pub fn harness_package(core: &Arc<Core>) -> HarnessFuture<HarnessPackage> {
    on_runtime(core, |c| async move {
        let view = inser_core::harness::harness_package(&c.harness).await?;
        from_value(to_value(view)?)
    })
}

/// Relit le catalogue signé maintenant et installe une version plus récente à côté.
pub fn check_harness_update(core: &Arc<Core>) -> HarnessFuture<HarnessUpdate> {
    on_runtime(core, |c| async move {
        let view = inser_core::harness::harness_package_update(&c.harness).await?;
        from_value(to_value(view)?)
    })
}

/// Un paquet tiers qui vient d'être installé (`harness_package_install`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledPackage {
    pub id: String,
    pub name: String,
    pub build: String,
}

/// Installe le paquet tiers de `source` (archive `.tar.gz` ou dossier de paquet) : il devient le
/// harness d'inser au prochain démarrage du daemon.
pub fn install_harness_package(core: &Arc<Core>, source: std::path::PathBuf) -> HarnessFuture<InstalledPackage> {
    on_runtime(core, |c| async move {
        let view = inser_core::harness::harness_package_install(&c.harness, source).await?;
        from_value(to_value(view)?)
    })
}

/// Retire le paquet tiers : le paquet du catalogue revient au prochain démarrage du daemon.
pub fn remove_harness_package(core: &Arc<Core>) -> HarnessFuture<()> {
    on_runtime(core, |c| async move { inser_core::harness::harness_package_remove(&c.harness).await })
}

/// Suit la mise à jour du harness (`harness_update_watch`) : `on_status` reçoit l'état tout de
/// suite puis à chaque changement, depuis un fil d'`inser-core`.
pub fn watch_harness_update(core: &Arc<Core>, on_status: impl Fn(UpdateStatus) + Send + Sync + 'static) {
    inser_core::harness::harness_update_watch(&core.harness, Arc::new(on_status));
}

/// Le canal des versions, à poser avant de joindre le harness ; changé pendant qu'il tourne, le
/// catalogue du canal est relu.
pub fn set_harness_channel(core: &Arc<Core>, channel: Channel) {
    inser_core::harness::harness_set_channel(&core.harness, channel);
}

/// Le harness à lancer (Kernel ou Bash), à poser avant de joindre le harness ; pris au prochain
/// démarrage du daemon.
pub fn set_harness_kind(core: &Arc<Core>, kind: HarnessKind) {
    inser_core::harness::harness_set_kind(&core.harness, kind);
}

/// Suit le lien de développement (build de debug seulement) : l'état tout de suite, puis à chaque
/// changement, depuis un fil d'`inser-core`.
pub fn watch_harness_source(core: &Arc<Core>, on_status: impl Fn(DevStatus) + Send + Sync + 'static) {
    inser_core::harness::dev_link::harness_source_watch(&core.harness, Arc::new(on_status));
}

/// Vérifie (et télécharge au besoin) le paquet de `choice`, sans rien prendre ni redémarrer.
pub fn prepare_harness_source(core: &Arc<Core>, choice: HarnessSource) -> HarnessFuture<Option<PreparedSource>> {
    on_runtime(core, move |c| async move { inser_core::harness::dev_link::harness_source_prepare(&c.harness, choice).await })
}

/// Ce que le dernier démarrage abouti a lancé (lu sans attendre ni lancer).
pub fn launched_harness(core: &Arc<Core>) -> Option<Launched> {
    inser_core::harness::harness_launched(&core.harness)
}

/// Redémarre le harness sur la version prête ; le précédent reprend si elle ne démarre pas.
pub fn apply_harness_update(core: &Arc<Core>) -> HarnessFuture<Applied> {
    on_runtime(core, |c| async move { inser_core::harness::harness_update_apply(&c.harness).await })
}

/// Arrête le daemon de la machine ; le prochain abonnement le relance (version de `current.txt`).
pub fn stop_harness(core: &Arc<Core>) -> HarnessFuture<()> {
    on_runtime(core, |c| async move { inser_core::harness::harness_stop(&c.harness).await })
}

/// Transport vers le daemon réel, via `inser-core`.
#[derive(Clone)]
pub struct CoreTransport {
    core: Arc<Core>,
    commands: Option<inser_core::harness::Commands>,
}

impl CoreTransport {
    pub fn new(core: Arc<Core>) -> Self {
        Self { core, commands: None }
    }

    fn commands(&self) -> inser_core::harness::Commands {
        self.commands.clone().unwrap_or_else(|| inser_core::harness::Commands::capture(&self.core.harness))
    }

    pub fn core(&self) -> &Arc<Core> {
        &self.core
    }

    /// Pour le store qui conserve le curseur réellement appliqué. Le décodage
    /// de l'instantané seul ne permet pas de confirmer la lecture.
    #[cfg(target_os = "macos")]
    pub fn projection(
        &self,
        proof: Option<inser_core::harness::service::ResumeProof>,
        events: inser_core::harness::service::ProjectionEvents,
    ) -> HarnessFuture<inser_core::harness::service::Projection> {
        on_runtime(&self.core, |c| async move { inser_core::harness::harness_projection(&c.harness, proof, events).await })
    }
}

/// Seul un type inconnu peut occuper une place dans le flux sans modifier la vue.
/// Une mise à jour connue mais illisible laisserait un trou dans la projection.
#[cfg(target_os = "macos")]
fn service_event(value: Value) -> Result<HarnessEvent, String> {
    let unreadable = || inser_core::i18n::tr(
        "Unreadable service event. Reconnect.", "Événement du service illisible. Reconnecte-toi.",
    ).to_owned();
    match value.get("type").and_then(Value::as_str) {
        Some("entries" | "delta" | "status" | "card" | "poolChanged" | "cardClosed" | "question"
            | "questionClosed" | "sessionMetadataChanged" | "transcriptChanged") => {
            // Les entrées Bash sans séquence ne sont pas valides sur le service.
            serde_json::from_value(value).map(HarnessEvent::Update).map_err(|_| unreadable())
        }
        Some(kind) if !kind.trim().is_empty() && kind != "harnessLost" => Ok(HarnessEvent::Ignored),
        _ => Err(unreadable()),
    }
}

impl HarnessTransport for CoreTransport {
    fn for_decision(&self) -> Option<Arc<dyn HarnessTransport>> {
        Some(Arc::new(Self { core: self.core.clone(), commands: Some(self.commands()) }))
    }

    fn relay(&self, method: &str, params: Value, to: inser_core::harness::RelayAccount) -> HarnessFuture<Value> {
        let call = self.commands().send(method.to_owned(), params, Some(to));
        on_runtime(&self.core, |_| call)
    }

    fn call(&self, method: &str, params: Value) -> HarnessFuture<Value> {
        // Construire la commande avant spawn, même si le runtime est occupé.
        let state = &self.core.harness;
        match method {
            inser_methods::FLAGS_FILE_SET => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                let on = match params.get("on") {
                    None | Some(Value::Null) => None,
                    Some(Value::Bool(value)) => Some(*value),
                    _ => return Box::pin(std::future::ready(Err(inser_core::i18n::tr("Invalid flag value", "Valeur du drapeau invalide").into()))),
                };
                let expected = match params.get("expectedFile") {
                    None => None,
                    Some(Value::String(path)) if !path.is_empty() => Some(path.clone()),
                    _ => return Box::pin(std::future::ready(Err(inser_core::i18n::tr("Invalid flag file", "Fichier de drapeaux invalide").into()))),
                };
                let call = self.commands().flags_at(name, on, expected);
                on_runtime(&self.core, |_| async move { to_value(call.await?) })
            }
            inser_methods::LOCAL_ACTIVITY | inser_methods::BASH_ACTIVITY => {
                let bash = method == inser_methods::BASH_ACTIVITY;
                on_runtime(&self.core, |c| async move {
                    let range: super::client::LocalActivityCall = serde_json::from_value(params).map_err(|e| e.to_string())?;
                    if bash {
                        to_value(inser_core::local_activity::bash_activity(&c.harness, range.since_ms, range.until_ms).await?)
                    } else {
                        to_value(inser_core::local_activity::local_activity(&c.history, &c.harness, range.since_ms, range.until_ms).await?)
                    }
                })
            }
            inser_methods::DIAGNOSE => on_runtime(&self.core, |c| async move {
                to_value(inser_core::harness::harness_diagnose(&c.harness).await?)
            }),
            inser_methods::TRUST_STATUS => {
                let call = inser_core::harness::trust_status(state);
                on_runtime(&self.core, |_| call)
            }
            inser_methods::METHODS => {
                let call = inser_core::harness::harness_methods(state);
                on_runtime(&self.core, |_| async move { to_value(call.await?) })
            }
            _ => {
                let call = inser_core::harness::Commands::call(state, self.commands.as_ref(), method.to_owned(), params);
                on_runtime(&self.core, |_| call)
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn subscribe(&self, sink: EventSink) -> HarnessFuture<Subscription> {
        // `harnessLost` : la sortie du daemon s'est fermée ; `harnessUpdate` : une version plus
        // récente s'est installée pendant qu'il tourne. Le reste : les updates du contrat.
        let (sink, open) = super::client::gated_sink(sink);
        on_runtime(&self.core, move |c| async move {
            let raw: inser_core::Sink<Value> = Arc::new(move |value: Value| {
                if let Some(event) = HarnessEvent::from_value(value) {
                    sink(event);
                }
            });
            let snapshot = inser_core::harness::harness_subscribe(&c.harness, raw).await?;
            bound_subscription(snapshot, open)
        })
    }

    #[cfg(target_os = "macos")]
    fn subscribe(&self, sink: EventSink) -> HarnessFuture<Subscription> {
        self.subscribe_from(None, Arc::new(move |event| match event {
            Ok((_, event)) => sink(event),
            Err(_) => sink(HarnessEvent::Lost),
        }))
    }

    #[cfg(target_os = "macos")]
    fn subscribe_from(
        &self,
        proof: Option<inser_core::harness::service::ResumeProof>,
        sink: super::client::ProjectionSink,
    ) -> HarnessFuture<Subscription> {
        use inser_core::harness::service::{Projection, jobs_of};
        use std::sync::atomic::{AtomicBool, Ordering};
        use inser_core::i18n::tr;

        let transport = self.clone();
        async move {
            let open = Arc::new(AtomicBool::new(true));
            let events = || -> inser_core::harness::service::ProjectionEvents {
                let gate = open.clone();
                let sink = sink.clone();
                Box::new(move |seq: Option<u64>, value: Value| {
                    if !gate.load(Ordering::SeqCst) {
                        return;
                    }
                    let event = if value["type"] == "serviceRevoked" {
                        Err(tr("Service access revoked. Reconnect.", "Accès au service révoqué. Reconnecte-toi.").into())
                    } else if seq.is_some() {
                        service_event(value).map(|event| (seq, event))
                    } else if let Some(event) = HarnessEvent::from_value(value) {
                        Ok((seq, event))
                    } else {
                        return;
                    };
                    if matches!(event, Err(_) | Ok((_, HarnessEvent::Lost))) {
                        gate.store(false, Ordering::SeqCst);
                    }
                    sink(event);
                })
            };
            let after = proof.as_ref().map(|p| p.cursor());
            let mut projection = transport.projection(proof, events()).await?;
            if matches!(projection, Projection::Resync) {
                projection = transport.projection(None, events()).await?;
            }
            let incomplete = || tr("Incomplete service snapshot. Reconnect.", "Instantané du service incomplet. Reconnecte-toi.").to_owned();
            let (snapshot, reading, replay_after) = match projection {
                Projection::Bound(value) => return bound_subscription(value, open),
                Projection::Snapshot(value, reading) => {
                    let snapshot: Result<Snapshot, _> = jobs_of(&value).ok_or_else(incomplete).and_then(|_| from_value(value));
                    match snapshot {
                        Ok(snapshot) => (snapshot, reading, None),
                        Err(reason) => {
                            open.store(false, Ordering::SeqCst);
                            smol::unblock(move || reading.revoke()).await?;
                            return Err(reason);
                        }
                    }
                }
                Projection::Replayed { events, reading } if after.and_then(|n| n.checked_add(events)) == Some(reading.cursor()) => {
                    (Snapshot::default(), reading, after)
                }
                Projection::Replayed { reading, .. } => {
                    smol::unblock(move || reading.revoke()).await?;
                    return Err(incomplete());
                }
                Projection::Resync => return Err(incomplete()),
            };
            let mut sub = Subscription::new(snapshot, open);
            sub.reading = Some(Arc::new(reading));
            sub.replay_after = replay_after;
            Ok(sub)
        }.boxed()
    }

    #[cfg(target_os = "macos")]
    fn attaching_to_service(&self) -> bool {
        self.core.harness.attaching_to_service()
    }

    fn is_real(&self) -> bool {
        true
    }
}

/// Vérifie les réponses réellement décodées par la fenêtre, sans lancer de tour ni de connexion
/// à un fournisseur. Le processus de test doit désigner son propre profil Orcharness vierge.
#[test]
#[ignore = "INSER_HARNESS_PACKAGE=<paquet RPC 4> ORCHARNESS_KERNEL_DATA=<dossier vide isolé>"]
fn orcharness_rpc_4_reponses_du_client_reel() {
    use super::{ActivityCall, HarnessClient, JournalCall, McpAddCall, McpEnableCall, McpNameCall,
        McpServerConfig, McpServersCall, UsageSummaryCall};
    use crate::usage_summary::{UsagePeriod, period_range};
    use futures::executor::block_on;
    use std::path::PathBuf;

    let data = PathBuf::from(std::env::var_os("ORCHARNESS_KERNEL_DATA").expect("profil de test isolé"));
    assert!(data.is_absolute() && data.read_dir().unwrap().next().is_none(), "profil de test vide requis");
    assert!(std::env::var_os("INSER_HARNESS_PACKAGE").is_some_and(|path| !path.is_empty()));
    let root = tempfile::tempdir().unwrap();
    let core = Arc::new(Core::new(inser_core::Paths {
        data_dir: None,
        local_data_dir: Some(root.path().to_owned()),
    }).unwrap());
    let client = HarnessClient::new(CoreTransport::new(core.clone()));
    let result: Result<(), String> = block_on(async {
        let package = harness_package(&core).await?;
        assert_eq!(package.source, "local");
        let sub = client.subscribe(Arc::new(|_| {})).await?;
        assert!(sub.snapshot.tasks.is_empty() && sub.snapshot.cards.is_empty() && sub.snapshot.questions.is_empty());
        let status = client.harness_status().await?;
        assert_eq!(status.rpc_protocol, Some(4));
        assert_eq!(status.question_protocol, Some(1));
        assert_eq!(status.card_payload_protocol, Some(1));
        assert_eq!(status.card_write_diff_protocol, Some(1));
        assert_eq!(status.denial_note_protocol, Some(1));
        assert!(client.card_write_diff("card-inexistante").await.is_err());
        assert_eq!(status.workers_protocol, Some(1));
        assert_eq!(status.plan_control_protocol, Some(1));
        assert_eq!(PathBuf::from(status.data_dir.unwrap()).canonicalize().unwrap(), data.canonicalize().unwrap());
        let methods: Vec<String> = from_value(client.call(inser_methods::METHODS, Value::Null).await?)?;
        assert!(methods.iter().any(|m| m == "harness_answer_question"));
        assert!(client.sessions().await?.is_empty());
        assert!(!client.engines().await.map_err(|e| format!("moteurs : {e}"))?.is_empty());
        client.kernels().await.map_err(|e| format!("noyaux : {e}"))?;
        client.flags().await.map_err(|e| format!("options : {e}"))?;
        client.engine_places().await.map_err(|e| format!("places : {e}"))?;
        client.provider_instances().await.map_err(|e| format!("instances : {e}"))?;
        // Déclaration fictive dans le profil jetable, jamais de sonde ni de lancement.
        let servers = client.mcp_servers(McpServersCall::default()).await.map_err(|e| format!("MCP : {e}"))?;
        assert_eq!(PathBuf::from(servers.file).parent().unwrap().canonicalize().unwrap(), data.canonicalize().unwrap());
        let name = "inser-test-inexistant".to_string();
        assert!(!servers.servers.iter().any(|server| server.name == name));
        let config = McpServerConfig {
            command: Some(name.clone()),
            env: Some([("DEMO".into(), "{env:INSER_TEST_DEMO}".into())].into()),
            ..Default::default()
        };
        client.add_mcp_server_orcharness(McpAddCall { name: name.clone(), config }).await?;
        client.enable_mcp_server(McpEnableCall { name: name.clone(), enabled: false }).await?;
        let servers = client.mcp_servers(McpServersCall::default()).await?;
        let server = servers.servers.iter().find(|server| server.name == name).expect("serveur ajouté");
        assert!(server.disabled);
        assert_eq!(server.variables, ["INSER_TEST_DEMO"]);
        client.remove_mcp_server(McpNameCall { name }).await?;
        client.trusted_projects().await.map_err(|e| format!("projets : {e}"))?;
        client.journal(JournalCall { limit: 5, ..Default::default() }).await.map_err(|e| format!("journal : {e}"))?;
        let day = period_range(UsagePeriod::Day, crate::now_ms(), &crate::zone::LocalZone);
        client.usage_summary(UsageSummaryCall { since_ms: day.since_ms, until_ms: day.until_ms }).await.map_err(|e| format!("usage : {e}"))?;
        client.activity(ActivityCall { since_ms: day.since_ms, utc_offset_minutes: 0 }).await.map_err(|e| format!("activité : {e}"))?;
        sub.unsubscribe();
        Ok(())
    });
    block_on(stop_harness(&core)).unwrap();
    result.unwrap();
}

/// De bout en bout, sans réseau ni compte : un paquet jetable dont le daemon Bash est un script
/// qui parle RPC 4 sur ses flux standard et s'annonce `orcharness-bash 0.2.0`. inser le lance
/// depuis le paquet, sur son profil Bash, la fenêtre s'y abonne et le reconnaît (`is_bash`),
/// puis repasse au Kernel, chacun sur ses données.
#[cfg(all(test, unix))]
pub(super) mod bash_launch_tests {
    #[cfg(target_os = "macos")]
    pub(in crate::harness) mod service_tests;

    use super::*;
    use crate::harness::{HarnessClient, set_harness_client};
    use crate::persist::{Storage, set_storage};
    use crate::store::{AgentsStore, HarnessLink};
    use gpui_kit::{AppContext as _, TestAppContext};
    use std::path::Path;

    /// Le daemon de test : `who` écrit dans son profil (Bash : `--data <dossier> --stdio`, rien
    /// d'autre ; Kernel : `ORCHARNESS_KERNEL_DATA`), puis une réponse par appel.
    fn stub(who: &str) -> String {
        let models = if who == "bash" {
            r#"[{"id":"opus","name":"Claude Opus"}]"#
        } else {
            r#"[{"id":"opus","name":"Opus","description":"Opus 5.5","efforts":["low","high"],"defaultEffort":"high","fast":{"id":"fast","description":"x"}}]"#
        };
        let (profile, version, engines) = if who == "bash" {
            (
                r#"[ "$1" = "--data" ] && [ "$3" = "--stdio" ] && [ "$#" = 3 ] || { echo "argv inattendu : $*" >&2; exit 2; }
data="$2"
mkdir -p "$data" && printf '%s\n' "$@" > "$data/argv""#,
                "orcharness-bash 0.2.0",
                r#"[{"id":"claude-bash","name":"Claude Code (Bash)","provider":"claude","enabled":true,"accounts":true,"logo":"claude"},{"id":"opencode","name":"OpenCode (Bash)","provider":"opencode","enabled":true,"accounts":true,"logo":"opencode"},{"id":"openrouter","name":"OpenRouter (Bash)","provider":"openrouter","enabled":false,"accounts":true,"logo":"openrouter"}]"#,
            )
        } else {
            // Comme orcharness-kerneld : `--rpc-protocol` imprime le protocole, sans rien toucher.
            (r#"[ "$1" = "--rpc-protocol" ] && { printf '4\n'; exit 0; }
data="$ORCHARNESS_KERNEL_DATA"
mkdir -p "$data""#, "orcharness-kernel 0.5.5",
            r#"[{"id":"claude","name":"Claude Code","provider":"claude","providerName":"Claude","accounts":true,"logo":"claude","isolation":"kernel","modeNames":{}}]"#)
        };
        let tasks = if who == "bash" {
            r#"[{"taskId":"desk-sur-bash","engine":"claude-bash","repo":"/bash","state":"running"}]"#
        } else { "[]" };
        format!(
            r#"#!/bin/sh
{profile}
printf '%s\n' "{who}" > "$data/who"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"harness_status"'*) printf '{{"id":%s,"result":{{"rpcProtocol":4,"version":"{version}","available":true,"engineSwitchProtocol":1,"dataDir":"%s"}}}}\n' "$id" "$data" ;;
    *'"subscribe"'*) printf '{{"id":%s,"result":{{"tasks":{tasks},"cards":[],"questions":[]}}}}\n' "$id" ;;
    *'"harness_engines"'*) printf '{{"id":%s,"result":%s}}\n' "$id" '{engines}' ;;
    *'"server_methods"'*) printf '{{"id":%s,"result":[{{"name":"harness_engine_accounts"}},{{"name":"harness_mcp_servers"}},{{"name":"harness_delete"}}]}}\n' "$id" ;;
    *'"harness_models"'*) printf '{{"id":%s,"result":%s}}\n' "$id" '{models}' ;;
    *'"harness_start"'*|*'"harness_send"'*) printf 'départ\n' >> "$data/sent"; printf '{{"id":%s,"result":null}}\n' "$id" ;;
    *'"harness_account"'*) printf '{{"id":%s,"result":{{"provider":"test","connected":true}}}}\n' "$id" ;;
    *'"harness_journal"'*) printf '{{"id":%s,"result":[]}}\n' "$id" ;;
    *) printf '{{"id":%s,"error":"unknown method"}}\n' "$id" ;;
  esac
done
"#
        )
    }

    fn sha256(path: &Path) -> String {
        let out = ["shasum", "sha256sum"]
            .iter()
            .find_map(|tool| {
                let mut command = std::process::Command::new(tool);
                if *tool == "shasum" {
                    command.args(["-a", "256"]);
                }
                command.arg(path).output().ok().filter(|o| o.status.success())
            })
            .expect("shasum ou sha256sum");
        String::from_utf8(out.stdout).unwrap().split_whitespace().next().unwrap().to_owned()
    }

    /// Un paquet Orcharness RPC 4 jetable : Kernel et Bash épinglés.
    fn package(dir: &Path) {
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let mut files = Vec::new();
        for (relative, who) in [("bin/orcharness-kerneld", "kernel"), (BASH_PROGRAM, "bash")] {
            let path = dir.join(relative);
            std::fs::write(&path, stub(who)).unwrap();
            files.push(format!(r#""{relative}":{{"sha256":"{}","executable":true}}"#, sha256(&path)));
        }
        let manifest = format!(
            r#"{{"format":1,"id":"orcharness","name":"Orcharness","version":"0.5.5+abcdef0","target":"{TARGET}",
            "launch":{{"protocol":1,"program":"bin/orcharness-kerneld","args":["--stdio"]}},"rpcProtocol":4,"files":{{{}}}}}"#,
            files.join(",")
        );
        std::fs::write(dir.join("harness.json"), manifest).unwrap();
    }

    async fn settle_on(store: &gpui_kit::Entity<AgentsStore>, cx: &mut TestAppContext, done: impl Fn(&AgentsStore) -> bool) {
        let reached = crate::test_wait::until(std::time::Duration::from_millis(25), || {
            cx.run_until_parked();
            store.read_with(cx, |s, _| done(s))
        });
        if reached {
            return;
        }
        panic!("le store n'a pas atteint l'état attendu : {:?}", store.read_with(cx, |s, _| s.link.clone()));
    }

    #[gpui_kit::test]
    async fn bash_lance_depuis_le_paquet_sur_son_profil_et_reconnu_par_la_fenetre(cx: &mut TestAppContext) {
        if ["INSER_HARNESS_PACKAGE", "ORCHARNESS_KERNEL_DATA", "ORCHARNESS_BASH_DATA"].iter().any(|v| std::env::var_os(v).is_some()) {
            return;
        }
        cx.executor().allow_parking();
        let work = tempfile::tempdir_in("/tmp").unwrap();
        let local = work.path().canonicalize().unwrap().join("local");
        let source = work.path().join("source");
        package(&source);
        let core = Arc::new(Core::new(inser_core::Paths { data_dir: Some(work.path().join("data")), local_data_dir: Some(local.clone()) }).unwrap());
        #[cfg(target_os = "macos")]
        let manifest = sha256(&source.join("harness.json"));
        let installed = core.runtime().block_on(inser_core::harness::harness_package_install(&core.harness, source)).unwrap();
        assert_eq!(installed.id, "orcharness");
        let storage = Storage::dir(work.path().join("data/agents"));
        crate::harness::update::store_setting(&storage, "kind", serde_json::json!(HarnessKind::Bash)).unwrap();
        let store = cx.update(|cx| {
            set_storage(cx, storage.clone());
            crate::compose::storage::set_local_store(cx, crate::compose::storage::LocalStore::memory());
            cx.set_global(inser_ui::core::CoreHandle(core.clone()));
            set_harness_client(cx, Some(HarnessClient::new(CoreTransport::new(core.clone()))));
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link_retry_ms = 0;
                s.liveness_ms = None;
                s
            });
            AgentsStore::set_global(cx, store.clone());
            store
        });
        let connect = store.update(cx, |s, cx| s.connect(cx));
        settle_on(&store, cx, |s| s.link == HarnessLink::Ready && s.engines.len() == 3).await;
        connect.await;
        store.read_with(cx, |s, _| {
            assert!(s.is_bash(), "la fenêtre reconnaît orcharness-bash");
            let launch = s.harness_launch.clone().unwrap();
            assert_eq!((launch.kind, launch.bash, launch.notice), (HarnessKind::Bash, true, None));
            assert_eq!(launch.version.as_deref(), Some("orcharness-bash 0.2.0"));
            assert!(!s.bash_paths_remote(), "Bash lancé ici travaille sur les dossiers de cette machine");
            assert_eq!(s.engines.iter().find(|e| e.id == "openrouter").map(|e| e.provider_name.as_str()), Some("OpenRouter"));
        });
        let bash_profile = std::path::absolute(local.join("orcharness-bash")).unwrap();
        let argv = std::fs::read_to_string(bash_profile.join("argv")).unwrap();
        assert_eq!(argv.lines().collect::<Vec<_>>(), ["--data", bash_profile.to_str().unwrap(), "--stdio"]);
        // À côté, le Kernel du paquet sert les réglages : ses moteurs, pas ceux des sessions.
        assert_eq!(std::fs::read_to_string(local.join("orcharness/who")).unwrap().trim(), "kernel");
        store.read_with(cx, |s, _| {
            assert!(s.harness_offers("harness_mcp_servers") && s.harness_offers("harness_start"));
            assert!(!s.harness_offers("harness_delete") && !s.harness_offers("harness_budget_pool"));
            assert_eq!(s.settings_engines().iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["claude"]);
            assert!(s.settings_engines()[0].accounts && s.engines.iter().all(|e| !e.accounts));
            assert!(s.kernel_only(crate::settings::pages::NamedPage::Mcp));
        });
        // Demandés avant les moteurs (session rouverte au démarrage), les modèles attendent : la
        // liste de noms de Bash ne s'installe pas à la place de celle du Kernel.
        let engines = store.update(cx, |s, _| std::mem::take(&mut s.engines));
        store.update(cx, |s, cx| s.load_models("claude-bash", false, None, cx)).await;
        store.update(cx, |s, _| {
            assert!(!s.models.contains_key("claude-bash"));
            s.engines = engines;
        });
        // Les modèles de la session : décrits par le Kernel, sans le mode rapide que Bash ignore.
        store.update(cx, |s, cx| s.load_models("claude-bash", false, None, cx)).await;
        store.read_with(cx, |s, _| {
            let model = &s.models["claude-bash"][0];
            assert_eq!((model.name.as_str(), model.efforts.len(), model.default_effort.as_deref()), ("Opus 5.5", 2, Some("high")));
            assert!(model.fast.is_none());
        });
        // Choisi sous le Kernel (`claude`), retrouvé sous Bash, qui le nomme autrement.
        store.read_with(cx, |s, _| {
            let kept = crate::defaults::Choice { engine: Some("claude".into()), model: Some("opus".into()), effort: None };
            assert_eq!(crate::defaults::initial_choice(&kept, &s.engines), ("claude-bash".into(), Some("opus".into()), None));
        });
        // Un Bash qui prend tout du compositeur : les mêmes choix qu'avec le Kernel.
        store.update(cx, |s, _| {
            assert!(s.text_only() && s.session_accounts("claude-bash").is_empty());
            let account = |id: &str| crate::harness::ListedAccount {
                account: crate::harness::EngineAccount { id: id.into(), label: None, created_at_ms: None, error: None, borrowed: id == "cli" },
                duplicate_of: None,
            };
            for engine in ["claude", "codex"] {
                s.meter_accounts.insert(engine.into(), vec![account("cli"), account("work")]);
            }
            s.bash_composer = true;
        });
        store.update(cx, |s, cx| s.load_models("claude-bash", true, None, cx)).await;
        store.read_with(cx, |s, _| {
            assert!(!s.text_only() && s.models["claude-bash"][0].fast.is_some());
            let ids = |engine: &str| s.session_accounts(engine).iter().map(|a| a.account.id.clone()).collect::<Vec<_>>();
            assert_eq!(ids("claude-bash"), ["cli", "work"]);
            assert!(ids("codex").is_empty(), "un Bash qui ne l'annonce pas laisse Codex sur le login de son CLI");
            assert_eq!(s.account_on("claude-bash", None).map(|a| a.account.id.as_str()), Some("cli"));
        });
        // Un Bash qui lance Codex sur ces comptes les offre aussi.
        store.update(cx, |s, _| {
            s.bash_account_engines = vec!["claude-bash".into(), "codex".into()];
            assert_eq!(s.session_accounts("codex").iter().map(|a| a.account.id.as_str()).collect::<Vec<_>>(), ["cli", "work"]);
            assert!(s.session_accounts("grok").is_empty());
        });
        // Un moteur que le Kernel ne décrit pas garde la liste de Bash.
        store.update(cx, |s, cx| s.load_models("opencode", false, None, cx)).await;
        store.read_with(cx, |s, _| assert_eq!(s.models["opencode"][0].name, "Claude Opus"));

        #[cfg(target_os = "macos")]
        store.update(cx, |s, cx| {
            assert!(s.queue_message("desk-sur-bash", crate::store::ComposedMessage {
                text: "suspendu".into(), files: vec![], choice: Default::default(), mode: Some(crate::harness::PermissionMode::Auto),
            }, cx));
            s.hold_queue("desk-sur-bash", cx);
        });
        // Repasser au Kernel depuis la fenêtre : gardé, redémarré, chacun sur son profil.
        // Pendant la bascule, les moteurs de la machine restent affichés.
        let before = cx.update(crate::harness::harness_client);
        let switch = cx.update(|cx| AgentsStore::switch_harness_kind(HarnessKind::Kernel, cx));
        settle_on(&store, cx, AgentsStore::switching_harness).await;
        store.read_with(cx, |s, _| assert_eq!(s.settings_engines().len(), 1));
        settle_on(&store, cx, |s| s.link == HarnessLink::Ready && s.harness_launch.as_ref().is_some_and(|l| l.kind == HarnessKind::Kernel)).await;
        switch.await.unwrap();
        settle_on(&store, cx, |s| !s.switching_harness()).await;
        store.read_with(cx, |s, _| assert!(!s.is_bash() && s.machine_engines.is_empty()));
        assert_eq!(crate::harness::update::stored_kind(&storage), HarnessKind::Kernel);
        assert_eq!(std::fs::read_to_string(local.join("orcharness/who")).unwrap().trim(), "kernel");
        assert_eq!(std::fs::read_to_string(bash_profile.join("who")).unwrap().trim(), "bash");
        // Une décision prise avant la bascule ne peut pas employer le nouveau daemon,
        // même si la préparation des paramètres s'est terminée après le changement.
        let now = cx.update(crate::harness::harness_client);
        assert!(before.same(&now));
        let relay = |client: HarnessClient| {
            let to = inser_core::harness::RelayAccount {
                kind: HarnessKind::Kernel, engine: "test".into(), provider: "test".into(), account: None,
            };
            client.for_relay(to).call("harness_send", serde_json::json!({"engine":"test"}))
        };
        let start = before.call("harness_start", Value::Null).await;
        let delayed = relay(before).await;
        assert!(start.is_err() && delayed.is_err(), "{start:?} {delayed:?}");
        let sent = local.join("orcharness/sent");
        assert!(!sent.exists() && !bash_profile.join("sent").exists());
        relay(now).await.unwrap();
        assert_eq!(std::fs::read_to_string(sent).unwrap(), "départ\n");
        #[cfg(target_os = "macos")]
        service_tests::from_bash(work, core.clone(), manifest, &store, cx).await;
        core.shutdown();
    }
}
