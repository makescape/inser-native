//! Connexion au harness, updates, transcripts, tâches et tours (port de `store.ts`).

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use futures::{FutureExt, StreamExt};
use gpui_kit::{AsyncApp, Context, Task, WeakEntity};
use serde_json::Value;

use super::*;
use crate::review::actions::correction::Confirmed;
use super::managed::Destination;
use crate::harness::managed::{ManagedAdmission, reason as copy_reason};
use crate::harness::native_import::ImportStarted;
use crate::harness::AuditNoteEvent;

enum StartWatch {
    Correction(Box<Confirmed>),
    Copy(Destination),
}

/// Le reçu appartient à la connexion de départ. Seule la connexion encore
/// courante peut recevoir les actions qui suivent le démarrage.
pub enum StartOutcome {
    Admitted { task: String, current: bool },
    Refused,
    Uncertain { task: String },
}

// Les appelants ordinaires ignorent toujours une réponse de l’ancienne connexion.
impl From<StartOutcome> for Option<String> {
    fn from(outcome: StartOutcome) -> Self {
        match outcome {
            StartOutcome::Admitted { task, current: true } => Some(task),
            _ => None,
        }
    }
}

// Après transmission, une erreur libre peut aussi venir du transport ou du
// décodage. Seuls des refus connus avant création autorisent un nouvel essai.
fn start_refused(error: &str) -> bool {
    inser_core::harness::is_account_refusal(error)
        || matches!(error, "la consigne est vide" | "la consigne dépasse 64 Kio"
            | "Method rejected: harness_start" | "méthode refusée : harness_start")
}

#[cfg(target_os = "macos")]
pub(super) mod projection;

#[cfg(test)]
mod model_tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StopAck {
    Confirmed,
    TurnChanged,
    Unsupported,
    Unconfirmed,
}
use crate::catalog::{forget, is_archived, is_side, set_side};
use crate::derive::merge_entries_into;
use crate::settings::follow::record_activity;
use crate::settings::pages::resolve_settings_page;
use crate::thread::goals::goal_entry;
use crate::usage::{meters_of, usage_key};

/// Tâches relues du journal au plus : au-delà, la liste des tâches passées est coupée.
const JOURNAL_LIMIT: u32 = 500;

/// Ce qu'un essai d'abonnement sait de lui-même.
#[derive(Default)]
struct Attempt {
    subscribed: bool,
    stopped: Option<String>,
    early: Vec<(Option<u64>, HarnessEvent)>,
}

/// Un transport peut relancer un autre daemon ou un autre profil. Garder son
/// identité sans retenir le client (ni son abonnement) pendant la coupure.
pub(super) struct SessionSource {
    transport: std::sync::Weak<dyn HarnessTransport>,
    version: String,
    data_dir: String,
}

impl SessionSource {
    // Le statut du Kernel local peut donner seulement le numéro de version.
    // Dans ce cas, seule la famille du processus lancé par Inser fait foi.
    fn known_version(version: &str, launched: Option<&crate::harness::core::Launched>) -> bool {
        use crate::harness::core::HarnessKind;
        let mut words = version.split_whitespace();
        match words.next() {
            Some("orcharness-bash") => words.next().is_some() && launched.is_none_or(|l| l.kind == HarnessKind::Bash),
            Some("orcharness-kernel") => words.next().is_some() && launched.is_none_or(|l| l.kind == HarnessKind::Kernel),
            _ => {
                let mut numbers = version.split('.');
                launched.is_some_and(|l| l.kind == HarnessKind::Kernel && l.version.as_deref() == Some(version))
                    && (0..3).all(|_| numbers.next().is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())))
                    && numbers.next().is_none()
            }
        }
    }

    fn identify(client: &HarnessClient, status: &HarnessStatus, launched: Option<&crate::harness::core::Launched>) -> Option<Self> {
        let data_dir = status.data_dir.as_ref()?;
        if !status.available || status.version.trim().is_empty() || data_dir.trim().is_empty() {
            return None;
        }
        // Le simulateur en mémoire n'annonce pas de version RPC et simule un chemin Windows.
        if !(client.mock().is_some() && status.rpc_protocol.is_none())
            && (status.rpc_protocol != Some(4)
                || !Self::known_version(&status.version, launched)
                || !std::path::Path::new(data_dir).is_absolute())
        {
            return None;
        }
        Some(Self {
            transport: Arc::downgrade(client.transport()),
            version: status.version.clone(),
            data_dir: data_dir.clone(),
        })
    }

    fn same(&self, other: &Self) -> bool {
        self.transport.ptr_eq(&other.transport) && self.version == other.version && self.data_dir == other.data_dir
    }
}

impl AgentsStore {
    pub fn service_review(&self) -> Option<String> {
        self.service_link?;
        if self.link == HarnessLink::Ready { return None }
        let notice = if self.service_restarted {
            tr("Service restarted. Review required.", "Service relancé. À relire.")
        } else {
            tr("Service state needs review.", "État du service à relire.")
        };
        Some(match &self.link {
            HarnessLink::Lost { reason, .. } => format!("{notice} {reason}"),
            _ => notice.into(),
        })
    }

    /// L'identité courte d'un hôte non connecté ne suffit pas pour retrouver
    /// les brouillons privés d'une session du même nom sur un autre profil.
    pub fn saved_draft_scope(&self, id: &str) -> Option<crate::compose::excerpts::DraftScope> {
        self.connected_profile()?;
        (self.connected && self.session_connected(id) && self.queue_access().is_ok()
            && !self.deleting.contains(id) && !self.rt.starting.contains(id)
            && !self.turn_edit_busy(id) && !self.steering.intents.contains_key(id))
            .then(|| crate::compose::excerpts::DraftScope { profile: self.draft_profile(), task: id.to_owned() })
    }

    pub(super) fn forget_saved_drafts(&self, id: &str, cx: &mut Context<Self>) {
        if self.connected_profile().is_none() || self.read_only_service().is_some() { return }
        let scope = crate::compose::excerpts::DraftScope { profile: self.draft_profile(), task: id.to_owned() };
        if let Err(reason) = crate::compose::drafts::saved::SavedDrafts::forget(&scope, cx) {
            Self::fail(cx, reason);
        }
    }

    pub fn read_only_service(&self) -> Option<&'static str> {
        let awaiting_snapshot = self.rt.subscription.is_none()
            && self.rt.service_guard.as_ref().is_some_and(|t| t.attaching_to_service());
        if self.link != HarnessLink::Ready && (self.service_link.is_some() || awaiting_snapshot) {
            return Some(tr("Service state needs review.", "État du service à relire."));
        }
        let link = self.service_link?;
        (!link.writer).then(|| tr(
            "Read only. You can take control when this profile is free.",
            "Consultation seule. Tu peux prendre la main dès que ce profil est libre.",
        ))
    }

    pub fn can_take_control(&self) -> bool {
        self.link == HarnessLink::Ready && !self.rt.promoting && self.service_link.is_some_and(|link| !link.writer)
    }

    #[cfg(target_os = "macos")]
    pub fn acknowledge_effects(&mut self, epoch: u64, seen: inser_core::harness::service::HostStatus, cx: &mut Context<Self>) -> Task<()> {
        let reading = self.rt.subscription.as_ref().and_then(|sub| sub.reading.clone());
        let Some(reading) = reading.filter(|_| self.rt.generation == epoch && self.link == HarnessLink::Ready
            && self.service_link.is_some_and(|l| l.writer && l.generation == seen.generation)
            && seen.commands_in_progress == 0 && (seen.interrupted.is_some() || !seen.uncertain.is_empty())) else {
            Self::fail(cx, tr("Refresh the host status", "Actualiser l’état de l’hôte"));
            return Task::ready(());
        };
        cx.spawn(async move |this, cx| {
            let result = smol::unblock(move || reading.acknowledge_review(&seen)).await;
            let next = this.update(cx, |s, cx| {
                if epoch != s.rt.generation { return None }
                if let Err(reason) = result {
                    Self::fail(cx, reason);
                    return None;
                }
                // Seule la nouvelle attestation actualise les effets et permet
                // de relire la file puis de vérifier les messages en vol.
                s.end_subscription(cx);
                s.rt.connecting = None;
                Some(s.connect(cx))
            });
            if let Ok(Some(task)) = next { task.await }
        })
    }

    #[cfg(target_os = "macos")]
    pub fn take_control(&mut self, cx: &mut Context<Self>) -> Task<()> {
        if !self.can_take_control() { return Task::ready(()) }
        let Some(reading) = self.rt.subscription.as_ref().and_then(|sub| sub.reading.clone()) else {
            return Task::ready(());
        };
        let generation = self.rt.generation;
        self.rt.promoting = true;
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            let result = smol::unblock(move || reading.promote()).await;
            let next = this.update(cx, |s, cx| {
                if generation != s.rt.generation { return None }
                s.rt.promoting = false;
                if let Err(reason) = result {
                    // L'hôte peut utiliser une autre langue que la fenêtre.
                    const EN: &str = "Cannot take over this profile.";
                    const FR: &str = "Impossible de prendre la main sur ce profil.";
                    Self::fail(cx, match reason.as_str() {
                        EN | FR => tr(EN, FR).to_owned(),
                        _ => reason,
                    });
                    s.changed(cx);
                    return None;
                }
                // Le socket a changé de rôle. Réabonner cette même connexion
                // sans arrêter le daemon ni réutiliser la projection de lecture.
                s.end_subscription(cx);
                s.rt.connecting = None;
                Some(s.connect(cx))
            });
            if let Ok(Some(task)) = next { task.await }
        })
    }

    /// S'abonne au harness (une fois) et charge l'état ; réabonne si le client a changé, ou si le
    /// lien est perdu (« Relancer »). La tâche rendue finit avec le chargement.
    pub fn connect(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let client = Self::client(cx);
        let same = self.rt.connected_to.as_ref().is_some_and(|c| c.same(&client));
        if same && (self.rt.connecting.is_some() || self.rt.subscription.is_some()) {
            return match self.rt.connecting.clone() {
                Some(connecting) => cx.spawn(async move |_, _| connecting.await),
                None => Task::ready(()),
            };
        }
        #[cfg(target_os = "macos")]
        let previous = self.rt.projection.take_saved();
        self.disconnect(cx);
        self.preview.begin(cx);
        #[cfg(target_os = "macos")]
        { self.rt.projection = previous; }
        // Le canal des versions choisi (Réglages › Application) : le harness en a besoin pour
        // s'installer au premier lancement.
        if client.is_real()
            && let Some(core) = cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.clone())
        {
            let storage = crate::persist::storage(cx);
            crate::harness::core::set_harness_channel(&core, crate::harness::update::stored_channel(&storage));
            // Le harness choisi (Kernel ou Bash), pris au démarrage du daemon.
            crate::harness::core::set_harness_kind(&core, crate::harness::update::stored_kind(&storage));
        }
        self.rt.generation += 1;
        // Une autre connexion doit d'abord confirmer que la copie est toujours libérée.
        self.changes.retain(|_, slot| !matches!(slot, ChangesSlot::Released { .. }));
        let generation = self.rt.generation;
        self.rt.connected_to = Some(client.clone());
        self.rt.service_guard = Some(client.transport().clone());
        self.rt.ready = false;
        self.rt.early.clear();
        let task = cx.spawn(async move |this, cx| Self::connecting(this, client, generation, cx).await);
        let shared = task.shared();
        self.rt.connecting = Some(shared.clone());
        cx.spawn(async move |_, _| shared.await)
    }

    /// Un essai d'abonnement : la souscription, ou `None` (connexion abandonnée, ou lien perdu
    /// au dernier essai). Un refus avant le dernier essai en programme un autre.
    async fn subscribe_attempts(
        this: &WeakEntity<Self>,
        client: &HarnessClient,
        generation: u64,
        cx: &mut AsyncApp,
    ) -> Option<Subscription> {
        let mut attempt = 1;
        loop {
            let state = Rc::new(RefCell::new(Attempt::default()));
            let (tx, mut rx) = futures::channel::mpsc::unbounded::<ProjectionEvent>();
            let sink: ProjectionSink = Arc::new(move |event| {
                let _ = tx.unbounded_send(event);
            });
            // Les événements de cet essai, dans l'ordre, sur le fil de l'interface.
            {
                let state = state.clone();
                let this = this.clone();
                cx.spawn(async move |cx| {
                    while let Some(event) = rx.next().await {
                        let state = state.clone();
                        let alive = this.update(cx, |s, cx| s.on_event(generation, event, &state, cx));
                        if alive.is_err() {
                            break;
                        }
                    }
                })
                .detach();
            }
            let result = client.subscribe_from(
                #[cfg(target_os = "macos")]
                this.update(cx, |s, _| s.resume_proof(client)).ok()?,
                sink,
            ).await;
            let retry = this
                .update(cx, |s, cx| {
                    let current = generation == s.rt.generation;
                    if !current {
                        if let Ok(sub) = &result {
                            s.preview.abandoned_snapshot(&sub.snapshot.tasks, cx);
                            sub.unsubscribe();
                        }
                        return Err(());
                    }
                    match result {
                        Ok(sub) => {
                            let mut state = state.borrow_mut();
                            state.subscribed = true;
                            if let Some(reason) = state.stopped.take() {
                                s.preview.abandoned_snapshot(&sub.snapshot.tasks, cx);
                                sub.unsubscribe();
                                s.lose(reason, None, cx);
                                return Err(());
                            }
                            s.rt.early.append(&mut state.early);
                            Ok(Some(sub))
                        }
                        Err(e) => {
                            // Une lecture échouée après rattachement se reprend
                            // par un geste explicite sur ce même service.
                            let attached = cx.try_global::<inser_ui::core::CoreHandle>().filter(|_| client.is_real())
                                .and_then(|core| core.0.harness.service_connection());
                            if attached.is_some() { s.adopt_service_link(attached); }
                            if attached.is_some() || attempt >= LINK_ATTEMPTS || e == crate::harness::core::NO_PACKAGE
                                || crate::harness::diagnostic::recovery_offer(cx).is_some()
                            {
                                s.lose(e, Some(attempt), cx);
                                return Err(());
                            }
                            s.link = HarnessLink::Connecting { attempt: attempt + 1 };
                            cx.emit(AgentsEvent::LinkChanged(s.link.clone()));
                            s.changed(cx);
                            Ok(None)
                        }
                    }
                })
                .ok()?;
            match retry {
                Err(()) => return None,
                Ok(Some(sub)) => return Some(sub),
                Ok(None) => {}
            }
            // L'attente avant le nouvel essai : annulée (`cancel_retry`), elle finit tout de suite.
            let (done, wait) = futures::channel::oneshot::channel::<()>();
            let ms = this
                .update(cx, |s, _| {
                    s.rt.retry_wait = Some(done);
                    s.link_retry_ms
                })
                .ok()?;
            if ms > 0 {
                let timer = cx.background_executor().timer(Duration::from_millis(ms));
                futures::future::select(timer, wait).await;
            }
            let current = this
                .update(cx, |s, _| {
                    s.rt.retry_wait = None;
                    s.rt.generation
                })
                .ok()?;
            if current != generation {
                return None;
            }
            attempt += 1;
        }
    }

    async fn connecting(this: WeakEntity<Self>, client: HarnessClient, generation: u64, cx: &mut AsyncApp) {
        let Some(mut sub) = Self::subscribe_attempts(&this, &client, generation, cx).await else {
            let _ = this.update(cx, |s, _| {
                if s.rt.generation == generation {
                    s.rt.connecting = None;
                }
            });
            return;
        };
        let preview = cx.update(|cx| crate::review::preview::settings::PreviewSettings::get(cx).is_some());
        let persistent = sub.persistent();
        #[cfg(target_os = "macos")]
        let reading = sub.reading.clone();
        let Ok(Some(snapshot)) = this.update(cx, |s, cx| {
            if s.rt.generation != generation {
                s.preview.abandoned_snapshot(&sub.snapshot.tasks, cx);
                sub.unsubscribe();
                return None;
            }
            #[cfg(target_os = "macos")]
            if let Err(reason) = s.begin_projection(&mut sub) {
                s.preview.abandoned_snapshot(&sub.snapshot.tasks, cx);
                sub.unsubscribe();
                s.lose(reason, None, cx);
                return None;
            }
            if !persistent { s.adopt_service_link(None); }
            let snapshot = std::mem::take(&mut sub.snapshot);
            if preview {
                s.preview.snapshot(&snapshot.tasks, cx);
            }
            s.rt.subscription = Some(sub);
            Some(snapshot)
        }) else { return };
        // Le daemon Bash parle aussi RPC 4 mais n'a pas server_methods. L'identifier avant
        // d'exposer le lien et de lancer les lectures d'arrière-plan. Le simulateur permet
        // en plus de tester l'arrivée tardive du statut d'un ancien serveur.
        let mut pending_status = client.harness_status();
        let initial_status = if client.is_real() {
            Some(pending_status.as_mut().await)
        } else {
            pending_status.as_mut().now_or_never()
        };
        let known = initial_status.as_ref().and_then(|status| status.as_ref().ok());
        let bash = known.is_some_and(HarnessStatus::is_bash);
        let bash_unavailable = bash && known.is_some_and(|status| !status.available);
        let rpc_protocol = known.and_then(|status| status.rpc_protocol);
        let bash_switch = known.and_then(|status| status.engine_switch_protocol);
        // Le snapshot ne liste que les tâches de ce daemon ; celles d'avant son démarrage restent
        // dans le journal du harness, fermées. Journal illisible ou coupé : la liste n'est pas
        // complète, un volet restauré n'est donc pas retiré faute d'y trouver sa tâche.
        let read = client.journal(JournalCall { limit: JOURNAL_LIMIT, kind: Some("task.created".into()), ..Default::default() });
        let methods = async {
            if bash {
                let mut methods: HashSet<String> = crate::harness::client::BASH_METHODS.iter().map(|m| m.to_string()).collect();
                // Les réglages que le Kernel sert à côté de Bash ; un daemon Bash joint par un relais n'en a pas.
                if client.is_real() {
                    let names = client.call(inser_methods::METHODS, serde_json::Value::Null).await.ok()?;
                    methods.extend(serde_json::from_value::<Vec<String>>(names).ok()?);
                }
                return Some(methods);
            }
            let names = client.call(crate::harness::client::inser_methods::METHODS, serde_json::Value::Null).await.ok()?;
            serde_json::from_value(names).ok()
        };
        // Une autre source peut répondre entre deux lectures. Demander son identité
        // dès chaque réponse, sans faire attendre le chargement du reste du store.
        let (key, sessions_key) = this.update(cx, |s, cx| {
            if preview && s.rt.generation == generation && client.same(&Self::client(cx)) {
                s.preview.identify(known, &client, cx);
                (s.preview.task_key(), s.preview.sessions_key())
            } else {
                ("tasks-unknown".into(), "sessions-unknown".into())
            }
        }).unwrap_or_default();
        let mut checks = Vec::new();
        let journal = async {
            let result = read.await;
            if preview {
                checks.push(client.harness_status());
                if let Ok(events) = &result {
                    let _ = this.update(cx, |s, cx| {
                        s.preview.journal_page(key.clone(), events, generation == s.rt.generation, cx);
                    });
                }
            }
            result
        };
        let (read, methods) = futures::join!(journal, methods);
        let identified = known.is_some_and(|st| st.available && st.rpc_protocol == Some(4)
            && st.data_dir.as_ref().is_some_and(|path| !path.trim().is_empty()));
        if (persistent && (methods.is_none() || !identified))
            || (client.is_real() && methods.is_none() && known.is_none())
        {
            let _ = this.update(cx, |s, cx| {
                if s.rt.generation == generation {
                    s.lose(
                        tr(
                            "Could not identify the harness and its capabilities. Try reconnecting.",
                            "Impossible d’identifier le harness et ses fonctions. Réessaie la connexion.",
                        )
                        .into(),
                        None,
                        cx,
                    );
                }
            });
            return;
        }
        let (recent, placements, complete) = match &read {
            Ok(events) => {
                let past = journal_tasks(events);
                let created: HashSet<&str> = events
                    .iter()
                    .filter(|e| e.kind == "task.created" && desktop_task(&e.task_id))
                    .map(|e| e.task_id.as_str())
                    .collect();
                let complete = events.len() < JOURNAL_LIMIT as usize && past.len() == created.len();
                (past, past_placements(events), complete)
            }
            Err(reason) if persistent => {
                let _ = this.update(cx, |s, cx| {
                    if s.rt.generation == generation { s.lose(reason.clone(), None, cx); }
                });
                return;
            }
            Err(_) => (Vec::new(), HashMap::new(), false),
        };
        // Bash n'a pas de liste durable : la fiche de création porte le titre de la session.
        let titles: Vec<(String, String)> = read.iter().flatten().filter_map(|e| {
            let title = crate::catalog::clean_title(e.payload.get("title")?.as_str()?)?;
            Some((e.task_id.clone(), title))
        }).collect();
        // Le journal plafonne à 500 créations et ignore les changements de moteur. La liste
        // durable complète les tâches vivantes sans jamais lancer ni reprendre un agent.
        let (past, rows, complete, warning) = if methods.as_ref().is_some_and(|m| m.contains("harness_sessions")) {
            let sessions = client.sessions().await;
            if preview {
                checks.push(client.harness_status());
            }
            match sessions {
                Ok(rows) => {
                    let (past, complete) = durable_tasks(&rows, recent);
                    (past, rows, complete, None)
                }
                Err(error) => (recent, vec![], false, Some(error)),
            }
        } else {
            (recent, vec![], complete, None)
        };
        let loaded = this.update(cx, |s, cx| {
            if s.rt.generation != generation {
                if preview {
                    let paths = rows.iter().filter_map(|row| row.repo.as_ref()).map(std::path::PathBuf::from)
                        .filter(|p| p.is_absolute()).collect();
                    s.preview.observe_paths(sessions_key, paths, cx);
                }
                return None;
            }
            let listed = warning.is_none();
            if persistent && (!complete || warning.is_some()) {
                let reason = warning.unwrap_or_else(|| tr("Incomplete session history. Reconnect.", "Historique incomplet. Reconnecte-toi.").into());
                s.lose(reason, None, cx);
                return None;
            }
            if let Some(reason) = warning {
                Self::toast(
                    cx,
                    tr_format!(
                        "History is incomplete. Only recent log entries could be loaded. {reason}",
                        "Historique incomplet. Seul le journal récent a pu être relu. {reason}"
                    ),
                    Tone::Warning,
                );
            }
            // Ce qu'un écran a lu pendant la connexion est un refus, gardé en cache : oublié,
            // la vue (`epoch`) le relit.
            s.forget_reads();
            s.harness_methods = methods;
            s.rpc_protocol = rpc_protocol;
            s.session_protocols = known.map(SessionProtocols::from_status).unwrap_or_default();
            s.learn_steering_profile(known);
            s.bash = bash;
            if let Err(e) = s.load_fresh_contexts(cx) { Self::fail(cx, e); }
            s.load_managed_choices(cx);
            s.load_continuations(cx);
            s.learn_quote_link(known);
            s.select_queue_profile();
            s.note_message_origin(true);
            s.select_plan_profile();
            if let Err(reason) = s.recheck_plan_role(cx) {
                s.lose(reason, None, cx);
                return None;
            }
            s.select_compaction_profile();
            if known.is_some() {s.select_history_profile();}
            s.select_child_profile();
            // Ce qu'inser a lancé : Bash choisi mais remplacé par le Kernel se dit tout de suite.
            s.harness_launch = client
                .is_real()
                .then(|| cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.clone()))
                .flatten()
                .and_then(|core| crate::harness::core::launched_harness(&core));
            if let Some(notice) = s.harness_launch.as_ref().and_then(|l| l.notice.clone()) {
                Self::toast(cx, notice, Tone::Warning);
            }
            s.rt.bash_unavailable = bash_unavailable;
            s.bash_no_project = bash && known.is_some_and(|status| status.no_project_protocol.unwrap_or(0) >= 1);
            s.bash_composer = bash && known.is_some_and(|status| status.composer_protocol.unwrap_or(0) >= 1);
            s.bash_account_engines = known.filter(|_| bash).and_then(|status| status.account_engines.clone()).unwrap_or_default();
            s.bash_npm_registry = bash && known.is_some_and(|status| status.npm_registry_protocol == Some(1));
            let deletes = known.and_then(|status| status.delete_protocol).filter(|_| bash).unwrap_or(0);
            (s.bash_delete, s.bash_keeps_work) = (deletes >= 1, deletes >= 2);
            s.bash_subagents = bash && known.is_some_and(|status| status.subagents_protocol.unwrap_or(0) >= 1);
            s.bash_mcp = bash && s.harness_offers("harness_mcp_servers") && known.is_some_and(|status| status.mcp_protocol.unwrap_or(0) >= 1);
            if bash {
                s.engine_switch_protocol = Some(bash_switch.unwrap_or(0));
                s.workers_protocol = Some(0);
            }
            if !persistent {
                s.mark_ready(generation, cx);
            }
            s.tasks = snapshot.tasks.into_iter().filter(|t| desktop_task(&t.task_id)).map(|t| (t.task_id.clone(), t)).collect();
            s.rt.conversation_revisions.clear();
            let mut revisions = s.rt.subscription.as_mut().map(|sub| std::mem::take(&mut sub.conversation_revisions)).unwrap_or_default();
            if bash {
                s.rt.harness_titles.extend(titles);
                // L’absence de marque sur une tâche de l’abonnement fait foi. Sa
                // création peut être antérieure à un changement de moteur ou de compte.
                for event in read.iter().flatten().filter(|e| e.kind == "task.created") {
                    if !s.tasks.contains_key(&event.task_id)
                        && let Some(revision) = event.payload.get("conversationHistoryRevision").and_then(serde_json::Value::as_u64)
                    {
                        let known = revisions.entry(event.task_id.clone()).or_default();
                        *known = (*known).max(revision);
                    }
                }
            }
            for task in past {
                s.tasks.entry(task.task_id.clone()).or_insert(task);
            }
            for (id, revision) in revisions {
                s.declare_conversation_revision(&id, revision);
            }
            s.rt.kernel_roles.clear();
            if let Ok(events) = &read {
                s.remember_kernel_roles(events);
            }
            let preview = s.verify_preview(&rows, read.ok(), listed, checks, cx);
            // Archivées depuis la dernière connexion : leurs files seront retenues ci-dessous.
            let mut archived_since = Vec::new();
            for row in rows.into_iter().filter(|row| s.tasks.contains_key(&row.task_id)) {
                if let Some(title) = row.title.as_deref().and_then(crate::catalog::clean_title) {
                    s.rt.harness_titles.insert(row.task_id.clone(), title);
                }
                let was = is_archived(&s.catalog, &row.task_id);
                crate::catalog::import_archive(&mut s.catalog, &row.task_id, row.archived.then_some(row.updated_at_ms));
                if !was && is_archived(&s.catalog, &row.task_id) {
                    archived_since.push(row.task_id);
                }
            }
            s.cards = snapshot.cards.into_iter().filter(|c| desktop_task(&c.task_id)).map(|c| (c.id.clone(), c)).collect();
            s.questions = snapshot.questions.into_iter().filter(|q| desktop_task(&q.task_id)).map(|q| (q.id.clone(), q)).collect();
            for id in s.cards.values().map(|c| &c.task_id).chain(s.questions.values().map(|q| &q.task_id)) {
                if is_archived(&s.catalog, id) {
                    s.catalog = crate::catalog::set_archived(&s.catalog, id, None);
                }
            }
            // Avant les nouvelles reçues pendant la connexion et la reprise des files : rien ne
            // part seul d'une session archivée pendant la coupure. Une session qui attend une
            // décision vient d'être rendue : elle n'est pas retenue.
            archived_since.retain(|id| is_archived(&s.catalog, id));
            s.hold_archived_queues(&archived_since, cx);
            // Le placement que le journal garde, pour une tâche que la fenêtre n'a pas démarrée.
            for (id, placement) in placements {
                let meta = s.meta.entry(id).or_default();
                if meta.placement.is_none() {
                    meta.placement = Some(placement);
                }
            }
            // Attendre le snapshot, le journal et les archives avant de décider du sort des onglets.
            let source = known.and_then(|status| SessionSource::identify(&client, status, s.harness_launch.as_ref()));
            let same = s.rt.session_source.as_ref().zip(source.as_ref()).is_some_and(|(a, b)| a.same(b));
            s.rt.session_source = source;
            s.rt.detached.retain(|id, repo| {
                same && !repo.trim().is_empty() && !crate::catalog::is_hidden(&s.catalog, id)
                    && s.tasks.get(id).is_some_and(|task| task.repo == *repo)
            });
            let mut screen = s.screen();
            // Une relecture partielle du même profil ne doit pas fermer ses volets.
            // Après une bascule explicite, l'ancien profil ne fait plus référence.
            let keep_missing = !complete && !s.rt.switching;
            screen.retain_sessions(|id| {
                !s.rt.detached.contains_key(id) && !id.starts_with("desk-cli-")
                    && !is_archived(&s.catalog, id) && (keep_missing || s.tasks.contains_key(id))
            });
            let left = s.active_project();
            s.apply_screen(screen);
            if let Some(left) = left {
                s.draft_after(left, cx);
            }
            s.rt.ready = true;
            s.changed(cx);
            for (seq, u) in std::mem::take(&mut s.rt.early) {
                if !s.apply_event(seq, u, cx) { return None }
            }
            let mut ids: Vec<_> = s.tasks.keys()
                .filter(|id| bash || !is_archived(&s.catalog, id) || !s.rt.harness_titles.contains_key(*id))
                .cloned()
                .collect();
            ids.sort_by_key(|id| !s.panes.contains(id) && !s.is_detached(id));
            Some((ids, preview))
        });
        let Ok(Some((ids, preview))) = loaded else { return };

        #[cfg(target_os = "macos")]
        if let Some(reading) = reading
            && let Err(reason) = Self::apply_projection(&this, generation, reading, cx).await
        {
            let _ = this.update(cx, |s, cx| {
                if s.rt.generation == generation { s.lose(reason, None, cx); }
            });
            return;
        }

        // `/goal` n'est offert que si le harness annonce les objectifs (AC-1.1) ; le moteur d'une
        // session ouverte ne se change que s'il annonce `engineSwitchProtocol`.
        {
            let this = this.clone();
            cx.spawn(async move |cx| {
                let status = match initial_status {
                    Some(status) => status,
                    None => pending_status.await,
                };
                let _ = this.update(cx, |s, cx| {
                    if s.rt.generation != generation {
                        return;
                    }
                    // Illisible : rien de sûr, `engine` ne part pas.
                    let switch = status.as_ref().ok().and_then(|st| st.engine_switch_protocol).unwrap_or(0);
                    s.learn_quote_link(status.as_ref().ok());
                    if let Ok(status) = &status {
                        s.rpc_protocol = status.rpc_protocol;
                        s.session_protocols = SessionProtocols::from_status(status);
                        s.load_policy(true, cx).detach();
                        s.note_message_origin(false);
                        s.learn_steering_profile(Some(status));
                        if let Err(e) = s.load_fresh_contexts(cx) { Self::fail(cx, e); }
                        s.load_managed_choices(cx);
                        s.select_queue_profile();
                        s.load_queue(cx);
                        cx.notify();
                        s.select_plan_profile();
                        s.select_compaction_profile();
                        s.select_history_profile();
                        s.reconcile_turn_edits(cx);
                        s.select_child_profile();
                        if status.rpc_protocol.is_none_or(|version| version <= 2) {
                            for task in s.tasks.values_mut() {
                                legacy_engine(task);
                            }
                        }
                        s.goal_protocol = status.goal_protocol;
                        s.workers_protocol = status.workers_protocol;
                        s.rt.legacy_workers = status.workers_protocol.is_none()
                            && status.rpc_protocol.is_none_or(|v| v == 1)
                            && s.harness_offers("harness_plan_assembly");
                        s.plan_control_protocol = status.plan_control_protocol;
                        s.card_payload_protocol = status.card_payload_protocol;
                        s.card_write_diff_protocol = status.card_write_diff_protocol;
                        s.rooted_starts = status.extra_directories() == crate::harness::ExtraDirectories::Negotiated
                            && crate::harness::review_names_roots(status);
                        s.denial_note_protocol = status.denial_note_protocol;
                        // Un travailleur a pu être adopté avant ce premier statut.
                        if s.workers_offered() {
                            let parents: HashSet<_> = s.tasks.values()
                                .filter(|t| t.engine.is_empty() && t.state != TaskState::Closed)
                                .filter_map(|t| s.coordinator_in(&t.task_id))
                                .collect();
                            for parent in parents {
                                s.read_worker_engines(parent, cx);
                            }
                        }
                    }
                    s.set_engine_switch_protocol(switch, cx);
                    // Les anciens messages Ask ont attendu le protocole de cette connexion.
                    let waiting: Vec<_> = s.queues.iter()
                        .filter(|(_, queue)| queue.items.iter().any(|m| m.mode == Some(PermissionMode::Ask)))
                        .map(|(id, _)| id.clone())
                        .collect();
                    for id in waiting {
                        s.pump(&id, false, cx).detach();
                    }
                });
            })
            .detach();
        }
        // La file gardée reprend sur ce lien : les messages incertains d'abord vérifiés. Les
        // consignes de guidage sans réponse restent à vérifier : jamais renvoyées seules.
        let _ = this.update(cx, |s, cx| {
            if s.rt.generation != generation { return }
            s.reconcile_steers(cx);
            s.reconcile_compactions(cx);
            s.reconcile_turn_edits(cx);
            s.recover_queues(cx).detach();
            s.welcome_back(cx);
        });
        // Le catalogue n'a pas servi (hors ligne…) : le paquet installé a pris le relais, à savoir.
        // (Une version prête qui attend le redémarrage : la pastille de la barre latérale.)
        if client.is_real() {
            let package = cx.update(|cx| inser_ui::core::CoreHandle::get(cx));
            let package = super::super::harness::core::harness_package(&package);
            let this = this.clone();
            cx.spawn(async move |cx| {
                if let Ok(p) = package.await {
                    let _ = this.update(cx, |s, cx| {
                        if s.rt.generation != generation {
                            return;
                        }
                        if let Some(w) = &p.warning {
                            Self::toast(cx, tr_format!("Harness package: {w}", "Paquet du harness : {w}"), Tone::Warning);
                        }
                    });
                }
            })
            .detach();
        }
        // Les moteurs se lisent pendant les transcripts ; un refus reste relisible sans reconnecter.
        let engines_done = this.update(cx, |s, cx| s.read_engines(generation, true, cx)).ok();
        // Les titres manquants et la recherche viennent des transcripts. La liste durable
        // n'est pas bornée : réserver de la place aux interactions, volets visibles d'abord.
        for batch in ids.chunks(16) {
            let Ok(Some(transcripts)) = this.update(cx, |s, cx| {
                if s.rt.generation != generation {
                    return None;
                }
                let mut reads = Vec::new();
                for id in batch {
                    if s.tasks.contains_key(id) {
                        reads.push(s.load_transcript(id, false, cx));
                    }
                }
                Some(reads)
            }) else { break };
            futures::future::join_all(transcripts).await;
        }
        if let Some(engines_done) = engines_done {
            engines_done.await;
        }
        preview.await;
        let _ = this.update(cx, |s, _| {
            if s.rt.generation == generation {
                s.rt.connecting = None;
            }
        });
    }

    /// Relit les moteurs sur le lien en place (« Réessayer » de la nouvelle session) : rien n'est
    /// déconnecté, les conversations, la consigne et ses fichiers restent. Hors d'un lien prêt, ou
    /// pendant une lecture déjà en vol (double appui), aucun nouvel appel ne part.
    pub fn reload_engines(&mut self, cx: &mut Context<Self>) -> Task<()> {
        if !self.connected || !matches!(self.link, HarnessLink::Ready) {
            return Task::ready(());
        }
        let reading = self.read_engines(self.rt.generation, false, cx);
        cx.spawn(async move |_, _| reading.await)
    }

    /// La lecture de `harness_engines` (et, sous Bash, des moteurs du Kernel d'à côté) pour la
    /// connexion `generation`. Une lecture de la même génération déjà en vol est rejointe ; une
    /// réponse d'une connexion abandonnée est ignorée. `announce` : un refus est aussi notifié.
    pub(super) fn read_engines(&mut self, generation: u64, announce: bool, cx: &mut Context<Self>) -> Shared<Task<()>> {
        if let Some((g, reading)) = &self.rt.engines_reading
            && *g == generation
        {
            return reading.clone();
        }
        if self.rt.generation != generation {
            return Task::ready(()).shared();
        }
        let client = self.rt.connected_to.clone().unwrap_or_else(|| Self::client(cx));
        let engines = if self.is_bash() { client.bash_engines() } else { client.engines() };
        // Sous Bash, les moteurs tels que les réglages les montrent ; illisibles ou absents : aucun.
        let beside = self.is_bash() && self.harness_offers("harness_engine_accounts");
        let machine = async move {
            match beside {
                true => client.machine_engines().await.unwrap_or_default(),
                false => Vec::new(),
            }
        };
        let ticket = self.rt.next_engines_read;
        self.rt.next_engines_read += 1;
        let reading = cx
            .spawn(async move |this, cx| {
                let (result, machine) = futures::join!(engines, machine);
                let _ = this.update(cx, |s, cx| {
                    if s.rt.engines_reading.as_ref().is_some_and(|(g, _)| *g == generation) {
                        s.rt.engines_reading = None;
                    }
                    if s.rt.generation != generation {
                        return;
                    }
                    match result {
                        Ok(engines) => {
                            // Un moteur disparu : sa page des réglages laisse la place à la liste.
                            // Partie avant une lecture déjà publiée (celle d'un drapeau) : la liste
                            // publiée, plus récente, reste. Sous Bash, celle-ci a aussi relu les
                            // moteurs d'à côté : les siens, plus anciens, ne les remplacent pas.
                            let accepted = s.accept_engines_read(ticket);
                            if accepted {
                                s.engines = engines;
                            }
                            if accepted || !s.is_bash() {
                                s.machine_engines = machine;
                            }
                            // Partie avant un enregistrement appliqué : son état activé confirmé reste.
                            s.keep_confirmed_engines(ticket);
                            s.engines_read = EnginesRead::Loaded;
                            s.rt.switching = false;
                            s.settings_page = resolve_settings_page(&s.settings_page, s.settings_engines());
                            s.changed(cx);
                            if s.harness_offers("harness_engine_accounts") {
                                s.load_meters(false, cx).detach();
                            }
                        }
                        // Partie avant une lecture déjà publiée (celle d'un drapeau) : son refus ne
                        // dit plus rien du registre en place, que la plus récente a lu.
                        Err(_) if s.engines_read_superseded(ticket) => {
                            s.engines_read = EnginesRead::Loaded;
                            s.changed(cx);
                        }
                        Err(e) => {
                            // Les moteurs déjà connus restent ; le refus, expurgé, se lit à l'écran.
                            let detail = crate::defaults::engines_error_detail(&e);
                            s.engines_read = EnginesRead::Failed(detail.clone());
                            s.changed(cx);
                            if announce {
                                Self::fail(cx, tr_format!("Could not read the engines. {detail}", "Lecture des moteurs impossible. {detail}"));
                            }
                        }
                    }
                });
            })
            .shared();
        self.rt.engines_reading = Some((generation, reading.clone()));
        if self.engines_read != EnginesRead::Pending {
            self.engines_read = EnginesRead::Pending;
            self.changed(cx);
        }
        reading
    }

    fn mark_ready(&mut self, generation: u64, cx: &mut Context<Self>) {
        self.connected = true;
        self.epoch = generation;
        self.load_policy(true, cx).detach();
        self.watch_liveness(generation, cx);
        if !matches!(self.link, HarnessLink::Lost { .. }) {
            self.link = HarnessLink::Ready;
            if std::mem::take(&mut self.service_restarted) {
                Self::toast(cx, tr("Service restarted. Review complete.", "Service relancé. Relecture terminée."), Tone::Info);
            }
            cx.emit(AgentsEvent::LinkChanged(self.link.clone()));
            // Le harness répond de nouveau : l'échec qui l'annonçait perdu (« Relancer ») part.
            if let Some(id) = self.rt.lost_toast.take() {
                crate::toasts::ToastsStore::global(cx).update(cx, |t, cx| t.dismiss(id, cx));
            }
        }
    }

    fn apply_event(&mut self, _seq: Option<u64>, event: HarnessEvent, cx: &mut Context<Self>) -> bool {
        #[cfg(target_os = "macos")]
        if let Err(reason) = self.note_sequence(_seq) {
            self.lose(reason, None, cx);
            return false;
        }
        match event {
            HarnessEvent::Update(update) => self.on_update(update, cx),
            HarnessEvent::ConversationChanged { update, revision } => {
                // Un reçu ou une relecture a pu précéder cette notification.
                if let Update::TranscriptChanged { task_id, .. } = &update
                    && (self.conversation_revision(task_id).is_none() || self.note_conversation_revision(task_id, revision))
                {
                    self.on_update(update, cx);
                }
            }
            HarnessEvent::TranscriptDirty { task_id, entries } if self.is_bash() && self.tasks.contains_key(&task_id) => {
                self.retire_bash_preview(&task_id, &entries, cx);
                self.refresh_bash_transcript(&task_id, cx);
            }
            HarnessEvent::Ignored | HarnessEvent::TranscriptDirty { .. } => {}
            HarnessEvent::Lost => unreachable!("Une perte d'abonnement ne passe pas par la file."),
        }
        #[cfg(target_os = "macos")]
        if _seq.is_some() {
            self.advance_projection(cx);
        }
        true
    }

    // Une activité attend aussi les mises à jour antérieures et l'instantané.
    fn queue_event(&mut self, seq: Option<u64>, event: HarnessEvent, attempt: &Rc<RefCell<Attempt>>, cx: &mut Context<Self>) {
        if !attempt.borrow().subscribed {
            attempt.borrow_mut().early.push((seq, event));
        } else if self.rt.ready {
            self.apply_event(seq, event, cx);
        } else {
            self.rt.early.push((seq, event));
        }
    }

    /// Un événement d'un essai d'abonnement.
    fn on_event(&mut self, generation: u64, event: ProjectionEvent, attempt: &Rc<RefCell<Attempt>>, cx: &mut Context<Self>) {
        if generation != self.rt.generation {
            return;
        }
        let reason = match event {
            Ok((_, HarnessEvent::Lost)) => {
                #[cfg(target_os = "macos")]
                if attempt.borrow().subscribed { self.save_projection(); }
                harness_stopped().to_string()
            }
            Ok((seq, event)) => return self.queue_event(seq, event, attempt, cx),
            Err(reason) => reason,
        };
        if attempt.borrow().subscribed {
            self.lose(reason, None, cx);
        } else {
            attempt.borrow_mut().stopped = Some(reason);
        }
    }

    fn end_subscription(&mut self, cx: &mut Context<Self>) {
        self.rt.bash_quote_admission = false;
        self.rt.promoting = false;
        self.rt.verifying.clear();
        if self.service_link.is_some() {
            self.mode_choice.clear();
        }
        self.rt.pending_reads.clear();
        self.rt.loading_transcripts.clear();
        self.rt.mode_reads.clear();
        self.rt.opencode_reads.clear();
        if let Some(sub) = self.rt.subscription.take() {
            sub.unsubscribe();
            #[cfg(target_os = "macos")]
            if let Some(reading) = sub.reading {
                cx.spawn(async move |_, _| {
                    // En cas de rupture ou de remplacement, la poignée est déjà caduque.
                    let _ = smol::unblock(move || reading.revoke()).await;
                }).detach();
            }
        }
        #[cfg(target_os = "macos")]
        self.rt.projection.reset();
    }

    /// Ce que les écrans lisent à la demande, vidé (relu par la vue à la nouvelle `epoch`).
    fn forget_reads(&mut self) {
        self.changes.clear();
        self.rt.changes_revisions.clear();
        self.rt.measured_turns.clear();
        self.models.clear();
        self.model_errors.clear();
        self.rt.loading_models.clear();
        // D'un harness à l'autre, la machine est la même : ses comptes et ses réglages restent à
        // l'écran au lieu de se vider puis de revenir.
        if self.rt.switching {
            // La réponse de la génération précédente sera ignorée. Une lecture
            // interrompue après le programme doit reprendre aussi les comptes.
            self.setup.retain(|_, st| !st.loading && st.op.is_none());
            self.usage.retain(|_, slot| !slot.loading);
        } else {
            self.setup.clear();
            self.providers = ProvidersSlot::default();
            self.mcp = McpSlot::default();
        }
        self.places = PlacesSlot::default();
        self.budgets.clear();
        self.trust = TrustSlot::default();
        self.memory = Default::default();
        self.forget_policy();
        self.extensions = Default::default();
        self.catalogs = Default::default();
        self.flags = FlagsSlot::default();
        self.fallbacks = FallbacksSlot::default();
        self.secrets = SecretsSlot::default();
        self.schedules = SchedulesSlot::default();
        self.usage_history = UsageHistory::default();
    }

    /// Les données venues du harness, vidées.
    fn empty_data(&mut self) {
        self.rt.kernel_roles.clear();
        self.rt.conversation_revisions.clear();
        #[cfg(target_os = "macos")]
        { self.rt.projection = Default::default(); }
        self.forget_reads();
        self.connected = false;
        self.link = HarnessLink::Connecting { attempt: 1 };
        self.rt.meters_read = false;
        self.tasks.clear();
        self.logs.clear();
        self.cards.clear();
        self.clear_questions();
        self.suspend_plans(true);
        self.meta.clear();
        self.echoes.clear();
        self.forget_pending_stops();
        self.rt.stop_after_start.clear();
        self.rt.user_stops.clear();
        self.rt.stop_calls.clear();
        self.rt.answering.clear();
        if self.rt.switching {
            self.machine_engines = self.settings_engines().to_vec();
        } else {
            self.machine_engines.clear();
            self.usage.clear();
            self.meter_accounts.clear();
        }
        self.engines.clear();
        self.engines_read = EnginesRead::Pending;
        self.harness_methods = None;
        self.bash = false;
        self.bash_no_project = false;
        self.bash_mcp = false;
        self.bash_composer = false;
        self.bash_account_engines.clear();
        self.bash_npm_registry = false;
        (self.bash_delete, self.bash_keeps_work) = (false, false);
        self.bash_subagents = false;
        self.harness_launch = None;
        self.deleting.clear();
        self.rpc_protocol = None;
        self.session_protocols = SessionProtocols::default();
        // Les fils sont vidés : plus rien à étiqueter, le prochain statut dira l'origine.
        self.rt.origin_announced = None;
        self.forget_steering_link();
        self.rt.fresh.sending.clear();
        self.rt.sent_quotes.clear();
        self.forget_compaction_link();
        self.turn_edits_lost();
        self.goal_protocol = None;
        self.workers_protocol = None;
        self.rt.legacy_workers = false;
        self.plan_control_protocol = None;
        self.card_payload_protocol = None;
        self.card_write_diff_protocol = None;
        self.rooted_starts = false;
        self.denial_note_protocol = None;
        // Relu sur le prochain lien ; les moteurs choisis (`engine_choice`) restent.
        self.engine_switch_protocol = None;
        self.engine_reverts.clear();
        self.goals.clear();
    }

    /// Une connexion abandonnée n'attend plus son nouvel essai.
    fn cancel_retry(&mut self) {
        if let Some(done) = self.rt.retry_wait.take() {
            let _ = done.send(());
        }
    }

    /// Le lien est perdu (AC-1.5) : refus de l'abonnement, ou arrêt du daemon. Les tâches restent
    /// affichées, les compteurs d'usage partent ; « Relancer » réabonne.
    pub(crate) fn lose(&mut self, reason: String, attempts: Option<u32>, cx: &mut Context<Self>) {
        self.rt.conversation_revisions.clear();
        // La barre de titre porte déjà l'arrêt et « Relancer ». Garder les diagnostics
        // précis et le comportement des anciennes fenêtres, sans doubler l'arrêt RPC 2 ou 4.
        let generic_stop = matches!(self.rpc_protocol, Some(2 | 4)) && attempts.is_none() && reason == harness_stopped();
        self.preview.invalidate(cx);
        self.rt.generation += 1;
        self.rt.switching = false;
        self.cancel_retry();
        self.rt.connecting = None;
        self.end_subscription(cx);
        self.rt.connected_to = None;
        self.link = HarnessLink::Lost { reason: reason.clone(), attempts };
        // Le harness qui reviendra peut être d'une autre version : relu à la reconnexion.
        self.rpc_protocol = None;
        self.session_protocols = SessionProtocols::default();
        self.forget_steering_link();
        self.rt.fresh.sending.clear();
        self.rt.sent_quotes.clear();
        self.forget_compaction_link();
        self.turn_edits_lost();
        self.goal_protocol = None;
        self.workers_protocol = None;
        self.rt.legacy_workers = false;
        self.plan_control_protocol = None;
        self.card_payload_protocol = None;
        self.card_write_diff_protocol = None;
        self.rooted_starts = false;
        self.denial_note_protocol = None;
        self.engine_switch_protocol = None;
        self.usage.clear();
        self.rt.liveness = None;
        self.clear_unresponsive(cx);
        self.forget_pending_stops();
        self.rt.user_stops.clear();
        self.rt.stop_calls.clear();
        // Plus de tour fantôme : ce qui tournait est marqué interrompu (la partie reçue reste),
        // ses demandes et ses arrêts en attente partent avec le harness.
        let mut lost = Vec::new();
        for task in self.tasks.values_mut().filter(|t| matches!(t.state, TaskState::Starting | TaskState::Running)) {
            task.state = TaskState::Failed;
            task.error = Some(lost_turn().to_string());
            lost.push(task.task_id.clone());
        }
        for id in &lost {
            self.echoes.remove(id);
            self.rt.stop_after_start.remove(id);
            // La réponse en flux n'a jamais été écrite par le harness : elle reste, figée.
            if let Some(log) = self.logs.get_mut(id)
                && let Some(delta) = log.delta.take().filter(|d| d.kind == DeltaKind::Text && !d.text.trim().is_empty())
            {
                let after_seq = log.entries.iter().map(|e| e.seq).max().unwrap_or(i64::MIN);
                let text = match self.cut.remove(id) {
                    Some(earlier) if earlier.after_seq == after_seq => format!("{}{}", earlier.text, delta.text),
                    _ => delta.text,
                };
                self.cut.insert(id.clone(), CutReply { after_seq, text, ts: crate::now_ms() });
            }
        }
        self.cards.clear();
        self.clear_questions();
        self.rt.answering.clear();
        self.suspend_plans(false);
        cx.emit(AgentsEvent::LinkChanged(self.link.clone()));
        self.changed(cx);
        // Une perte d'une autre raison remplace la précédente : une seule reste affichée.
        if let Some(previous) = self.rt.lost_toast.take() {
            crate::toasts::ToastsStore::global(cx).update(cx, |t, cx| t.dismiss(previous, cx));
        }
        // Aucun paquet installé n'est pas une panne : la barre de titre et les écrans du harness
        // proposent l'installation, « Relancer » n'y changerait rien.
        if self.link.missing_package() || generic_stop || crate::harness::diagnostic::recovery_offer(cx).is_some() {
            return;
        }
        let id = Self::toast_action(cx, reason, Tone::Error, tr("Restart", "Relancer"), |s, cx| s.connect(cx).detach());
        self.rt.lost_toast = Some(id);
    }

    /// La veille de vivacité de la connexion `generation` : un `harness_status` à intervalle
    /// régulier ; sans réponse dans le délai, « Le harness ne répond pas » (une notification qui
    /// reste) ; la première réponse suivante la retire, le tour reprend où il en était. Un long
    /// outil ne la déclenche pas : le harness répond pendant.
    pub(crate) fn watch_liveness(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some((every, within)) = self.liveness_ms else { return };
        let client = Self::client(cx);
        self.rt.liveness = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(every)).await;
                let live = this.update(cx, |s, _| s.rt.generation == generation && s.connected).unwrap_or(false);
                if !live {
                    return;
                }
                let ping = client.harness_status();
                let timeout = cx.background_executor().timer(Duration::from_millis(within));
                // Une réponse, même un refus, dit que le harness vit.
                let answer = match futures::future::select(ping, Box::pin(timeout)).await {
                    futures::future::Either::Left((status, _)) => Some(status),
                    futures::future::Either::Right(_) => None,
                };
                let kept = this.update(cx, |s, cx| {
                    if s.rt.generation != generation {
                        return false;
                    }
                    s.preview.check_status(answer.as_ref().and_then(|r| r.as_ref().ok()), &client, cx);
                    if let Some(status) = answer {
                        // Le même ping détecte le rétablissement de Bubblewrap, sans autre lecture.
                        if s.is_bash() && let Ok(status) = status && status.is_bash() {
                            s.rt.bash_unavailable = !status.available;
                        }
                        if s.unresponsive.is_some() {
                            s.clear_unresponsive(cx);
                            Self::toast(cx, tr("The harness is responding again.", "Le harness répond de nouveau."), Tone::Info);
                            s.changed(cx);
                        }
                    } else if s.unresponsive.is_none() {
                        s.unresponsive = Some(crate::now_ms());
                        let id = Self::toast_action_for(cx, unresponsive(), Tone::Warning, tr("Restart", "Relancer"), Some(0), |s, cx| s.restart_harness(cx).detach());
                        s.rt.unresponsive_toast = Some(id);
                        s.changed(cx);
                    }
                    true
                });
                if !matches!(kept, Ok(true)) {
                    return;
                }
            }
        }));
    }

    /// Le harness répond (ou le lien est parti) : plus de « ne répond pas ».
    fn clear_unresponsive(&mut self, cx: &mut Context<Self>) {
        self.unresponsive = None;
        if let Some(id) = self.rt.unresponsive_toast.take() {
            crate::toasts::ToastsStore::global(cx).update(cx, |t, cx| t.dismiss(id, cx));
        }
    }

    /// Redémarre le daemon de la machine puis réabonne : une version installée en attente est
    /// prise. Sans effet hors de l'application (harness simulé).
    pub fn restart_harness(&mut self, cx: &mut Context<Self>) -> Task<()> {
        if !Self::client(cx).is_real() {
            return Task::ready(());
        }
        self.close_for_restart(cx);
        let core = inser_ui::core::CoreHandle::get(cx);
        let stop = crate::harness::core::stop_harness(&core);
        let generation = self.rt.generation;
        cx.spawn(async move |this, cx| {
            let result = stop.await;
            if let Ok(Some(task)) = this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return None;
                }
                // Sans confirmation, la place peut encore être occupée. Seul un
                // nouveau geste doit risquer de représenter la même identité.
                if let Err(reason) = result {
                    s.lose(reason, None, cx);
                    return None;
                }
                Some(s.connect(cx))
            }) {
                task.await;
            }
        })
    }

    /// L'arrêt voulu du harness n'est pas une perte de lien : l'abonnement se ferme d'abord.
    fn close_for_restart(&mut self, cx: &mut Context<Self>) {
        self.rt.bash_quote_admission = false;
        self.rt.sent_quotes.clear();
        self.preview.invalidate(cx);
        #[cfg(target_os = "macos")]
        self.save_projection();
        self.connected = false;
        self.rt.generation += 1;
        self.rt.connecting = None;
        self.rt.pending_reads.clear();
        self.rt.loading_transcripts.clear();
        self.rt.mode_reads.clear();
        self.rt.opencode_reads.clear();
        if let Some(sub) = self.rt.subscription.take() {
            sub.unsubscribe();
        }
        #[cfg(target_os = "macos")]
        self.rt.projection.reset();
        self.rt.connected_to = None;
        self.cancel_retry();
        self.link = HarnessLink::Connecting { attempt: 1 };
        cx.emit(AgentsEvent::LinkChanged(self.link.clone()));
        self.changed(cx);
    }

    /// « Redémarrer pour mettre à jour » : l'abonnement se ferme, puis `inser-core` redémarre le
    /// harness sur la version prête, et revient au précédent si elle ne démarre pas. Le
    /// réabonnement (« Reconnexion ») est laissé à l'écran de mise à jour, qui le suit.
    pub fn apply_harness_update(&mut self, cx: &mut Context<Self>) -> Task<Result<crate::harness::core::Applied, String>> {
        if !Self::client(cx).is_real() {
            return Task::ready(Err(tr("Mock harness. Nothing to update.", "Harness simulé : rien à mettre à jour.").into()));
        }
        // Avant de demander l'arrêt : le moteur ne note plus rien ensuite.
        let noted = self.note_update(AuditNoteEvent::UpdateInstalled, None, cx);
        cx.spawn(async move |this, cx| {
            noted.await?;
            let apply = this.update(cx, |s, cx| {
                s.rt.session_source = None;
                s.close_for_restart(cx);
                crate::harness::core::apply_harness_update(&inser_ui::core::CoreHandle::get(cx))
            });
            apply.map_err(|e| e.to_string())?.await
        })
    }

    /// Les tours en cours (sessions et travailleurs) : un redémarrage du harness les arrête.
    pub fn running_turns(&self) -> usize {
        self.tasks.values().filter(|t| matches!(t.state, TaskState::Running | TaskState::Starting)).count()
    }

    /// Deux paquets différents peuvent annoncer la même version et le même dossier.
    pub(crate) fn restart_after_package_change(&mut self, cx: &mut Context<Self>) -> Task<()> {
        self.rt.session_source = None;
        self.restart_harness(cx)
    }

    /// Installe le paquet tiers de `source` (archive `.tar.gz` ou dossier de paquet), puis
    /// redémarre le harness pour le prendre : les tours en cours s'arrêtent, le journal garde
    /// les sessions. Le harness simulé n'a pas de paquet.
    pub fn install_harness_package(
        source: std::path::PathBuf,
        cx: &mut gpui_kit::App,
    ) -> Task<Result<crate::harness::core::InstalledPackage, String>> {
        if !Self::is_real_harness(cx) {
            return Task::ready(Err(tr("Mock harness. No package to install.", "Harness simulé : aucun paquet à installer.").into()));
        }
        let Some(core) = cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.clone()) else {
            return Task::ready(Err(tr("Inser did not start its backend.", "Inser n'a pas démarré son backend.").into()));
        };
        let store = Self::global(cx);
        let noted = store.update(cx, |s, cx| s.note_update(AuditNoteEvent::UpdateInstalled, None, cx));
        cx.spawn(async move |cx| {
            noted.await?;
            let installed = crate::harness::core::install_harness_package(&core, source).await?;
            store.update(cx, Self::restart_after_package_change).await;
            Ok(installed)
        })
    }

    /// Change le harness lancé (Kernel ou Bash, Réglages › Application) : gardé, posé dans
    /// `inser-core`, puis le harness redémarre dessus (les tours en cours s'arrêtent : la
    /// fenêtre demande avant). Chaque harness garde ses sessions dans son profil ; la liste
    /// montre celles du harness qui tourne. Le harness simulé n'en a qu'un.
    pub fn switch_harness_kind(kind: crate::harness::core::HarnessKind, cx: &mut gpui_kit::App) -> Task<Result<(), String>> {
        if !Self::is_real_harness(cx) {
            return Task::ready(Err(tr("Mock harness. There is only one harness.", "Harness simulé : il n'y a qu'un harness.").into()));
        }
        let Some(core) = cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.clone()) else {
            return Task::ready(Err(tr("Inser did not start its backend.", "Inser n'a pas démarré son backend.").into()));
        };
        if let Err(e) = core.harness.check_kind_change(kind) {
            return Task::ready(Err(e));
        }
        if let Err(e) = crate::harness::update::store_setting(&crate::persist::storage(cx), "kind", serde_json::json!(kind)) {
            return Task::ready(Err(e));
        }
        crate::harness::core::set_harness_kind(&core, kind);
        let store = Self::global(cx);
        cx.spawn(async move |cx| {
            store.update(cx, |s, cx| {
                s.rt.switching = true;
                s.restart_after_package_change(cx)
            }).await;
            Ok(())
        })
    }

    /// Retire le paquet tiers et relance le harness : sans autre paquet installé, il s'arrête.
    pub fn remove_harness_package(cx: &mut gpui_kit::App) -> Task<Result<(), String>> {
        let Some(core) = cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.clone()) else {
            return Task::ready(Err(tr("Inser did not start its backend.", "Inser n'a pas démarré son backend.").into()));
        };
        let remove = crate::harness::core::remove_harness_package(&core);
        let store = Self::global(cx);
        cx.spawn(async move |cx| {
            remove.await?;
            store.update(cx, Self::restart_after_package_change).await;
            Ok(())
        })
    }

    /// Se désabonne et oublie les données du harness.
    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.preview.invalidate(cx);
        self.rt.generation += 1;
        self.cancel_retry();
        self.end_subscription(cx);
        self.rt.connected_to = None;
        self.rt.connecting = None;
        self.rt.ready = false;
        self.rt.early.clear();
        self.rt.dirty_bash_transcripts.clear();
        self.rt.loading_changes.clear();
        self.rt.measured_turns.clear();
        self.rt.transcript_resets.clear();
        self.rt.transcript_revisions.clear();
        self.rt.harness_titles.clear();
        self.rt.adopting.clear();
        self.rt.seen_states.clear();
        self.rt.rules.disconnected();
        self.rt.loading_setup.clear();
        self.rt.following_updates.clear();
        self.rt.wanted_limits.clear();
        self.rt.loading_places = false;
        self.rt.usage_reads.clear();
        self.rt.usage_chains.clear();
        self.rt.used_up.clear();
        self.rt.sent.clear();
        self.rt.admissions.clear();
        self.rt.deferred_quota.clear();
        self.quota_offers.clear();
        self.rt.summary_read = None;
        crate::review::files::TaskFiles::disconnect(cx);
        crate::review::files::compare::DiffCompare::disconnect(cx);
        self.pane_project = self.active_project();
        self.empty_data();
        self.changed(cx);
    }

    /// Un travailleur lancé depuis l'ouverture de la fenêtre, ou la session d'une règle programmée :
    /// sa vue vient de son `task.created`, son état de la dernière nouvelle reçue.
    pub(super) fn adopt_worker(&mut self, id: String, cx: &mut Context<Self>) {
        if !self.rt.adopting.insert(id.clone()) {
            return;
        }
        let generation = self.rt.generation;
        let key = self.preview.task_key();
        let read = Self::client(cx).journal(JournalCall {
            limit: 1,
            kind: Some("task.created".into()),
            task_id: Some(id.clone()),
            ..Default::default()
        });
        cx.spawn(async move |this, cx| {
            let events = read.await;
            let _ = this.update(cx, |s, cx| {
                if let Ok(events) = &events {
                    s.preview.remember(key, events, cx);
                }
                if generation != s.rt.generation {
                    return;
                }
                s.rt.adopting.remove(&id);
                // Journal illisible : la prochaine nouvelle du travailleur relance la lecture.
                let Ok(events) = events else { return };
                let parent = s.coordinator_in(&id);
                if s.tasks.contains_key(&id) || (parent.is_none() && !s.rule_started(&id)) {
                    return;
                }
                let Some(mut view) = journal_tasks(&events).into_iter().find(|t| t.task_id == id) else { return };
                if s.rpc_protocol.is_some_and(|p| p <= 2) || s.rt.legacy_workers {
                    legacy_engine(&mut view);
                }
                if let Some(parent) = parent.filter(|_| view.engine.is_empty() && s.workers_offered()) {
                    s.read_worker_engines(parent, cx);
                }
                let seen = s.rt.seen_states.remove(&id);
                let placement = past_placements(&events).get(&id).copied().unwrap_or(Placement::Worktree);
                let (state, error) = seen.unwrap_or((TaskState::Running, None));
                s.tasks.insert(id.clone(), TaskView { state, error, ..view });
                s.remember_kernel_roles(&events);
                s.meta.entry(id.clone()).or_default().placement = Some(placement);
                s.mark_rule_session(&id);
                s.changed(cx);
                s.load_transcript(&id, false, cx).detach();
            });
        })
        .detach();
    }

    /// La création RPC 4 ne nomme que l'instance. La liste du coordinateur donne le moteur
    /// des travailleurs déjà admis. Une seule lecture, sans retarder l'affichage du fil.
    fn read_worker_engines(&self, parent: String, cx: &mut Context<Self>) {
        let generation = self.rt.generation;
        let read = Self::client(cx).workers(TaskCall { task_id: parent.clone() });
        cx.spawn(async move |this, cx| {
            // Lecture indisponible : la reprise exigera le choix explicite du moteur.
            let Ok(list) = read.await else { return };
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation {
                    return;
                }
                let mut changed = false;
                for worker in list.workers {
                    let id = &worker.task_id;
                    if !worker.engine.trim().is_empty()
                        && s.coordinator_in(id).as_deref() == Some(&parent)
                        && s.pending_engine(id).is_none()
                        && let Some(task) = s.tasks.get_mut(id)
                        && task.engine.is_empty() && task.state != TaskState::Closed
                    {
                        task.engine = worker.engine;
                        if s.worker_model_missing(id) {
                            s.read_mode(id, cx).detach();
                        }
                        changed = true;
                    }
                }
                if changed {
                    s.changed(cx);
                }
            });
        }).detach();
    }

    /// Une update du harness : appliquée, puis ce qui en suit (adoption, objectifs, file, places…).
    pub(crate) fn on_update(&mut self, u: Update, cx: &mut Context<Self>) {
        // Une nouvelle d'un travailleur que la fenêtre ne connaît pas encore : il est adopté.
        let about = match &u {
            Update::Card { card } => card.task_id.clone(),
            Update::Question { question } => question.task_id.clone(),
            Update::Entries { task_id, .. }
            | Update::Delta { task_id, .. }
            | Update::Status { task_id, .. }
            | Update::PoolChanged { task_id, .. }
            | Update::QuestionClosed { task_id, .. }
            | Update::SessionMetadataChanged { task_id, .. }
            | Update::TranscriptChanged { task_id, .. }
            | Update::CardClosed { task_id, .. } => task_id.clone(),
        };
        if about.starts_with("desk-cli-") {
            return;
        }
        let mut adopted = false;
        if !self.tasks.contains_key(&about) && self.coordinator_in(&about).is_some() {
            adopted = true;
            if let Update::Status { state, error, .. } = &u {
                self.rt.seen_states.insert(about.clone(), (*state, error.clone()));
            }
            self.adopt_worker(about.clone(), cx);
        } else if !self.tasks.contains_key(&about) && self.service_link.is_some() {
            if let Update::Status { state, error, .. } = &u {
                self.rt.seen_states.insert(about.clone(), (*state, error.clone()));
            }
            self.ask_rules(&about, cx);
        }
        let before = match &u {
            Update::Status { task_id, .. } => self.tasks.get(task_id).map(|t| t.state),
            _ => None,
        };
        apply_update(&mut self.tasks, &mut self.logs, &mut self.cards, &u);
        // Bash enregistre le message avant de notifier running mais ne l'émet pas en direct.
        // Même un tour très court est donc bien parti si idle précède la relecture du fil.
        if self.is_bash() && matches!(u, Update::Status { .. }) && self.tasks.contains_key(&about) {
            self.refresh_bash_transcript(&about, cx);
        } else if let Some((task_id, lost)) = settle_echo(&mut self.echoes, &u) {
            // Le tour a fini sans le prendre : plus rien à arrêter, le message revient au champ.
            self.rt.stop_after_start.remove(&task_id);
            self.rt.user_stops.remove(&task_id);
            self.restore_unsent(&task_id, &lost, cx);
        }
        self.release_stop(&about, cx);
        let stopped = self.rt.user_stops.contains(&about);
        match &u {
            Update::CardClosed { card_id, .. } => {
                self.rt.answering.remove(card_id);
            }
            Update::Question { question } => {
                self.rt.question_reads.remove(&question.task_id);
                self.questions.insert(question.id.clone(), question.clone());
                if is_archived(&self.catalog, &question.task_id) {
                    self.catalog = crate::catalog::set_archived(&self.catalog, &question.task_id, None);
                }
            }
            Update::QuestionClosed { task_id, question_id } => self.close_question(task_id, question_id, cx),
            Update::SessionMetadataChanged { task_id, title, archived, .. } if self.tasks.contains_key(task_id) => {
                if let Some(title) = title.as_deref().and_then(crate::catalog::clean_title) {
                    self.rt.harness_titles.insert(task_id.clone(), title);
                }
                if let Some(archived) = archived {
                    let at = (*archived && !self.waiting(task_id)).then(crate::now_ms);
                    crate::catalog::import_archive(&mut self.catalog, task_id, at);
                    if is_archived(&self.catalog, task_id) {
                        self.drop_pane(task_id);
                        self.hold_queue(task_id, cx);
                    }
                }
            }
            Update::TranscriptChanged { task_id, seq, .. } if self.tasks.contains_key(task_id) => {
                let revision = self.rt.transcript_resets.get(task_id).copied().unwrap_or_else(|| self.transcript_revision(task_id));
                if *seq > revision {
                    self.invalidate_transcript(task_id, *seq, cx);
                }
            }
            Update::Status { task_id, state: TaskState::Failed | TaskState::Closed | TaskState::Idle, .. } => {
                if !self.rt.stop_after_start.contains(task_id) {
                    self.rt.user_stops.remove(task_id);
                }
                self.steer_turn_over(task_id);
                self.drop_questions(task_id);
                // Rouverte pour une réponse, puis refermée faute de moteur : la question reste.
                self.refresh_left_question(task_id, cx).detach();
            }
            // Un message a rouvert la session : la question laissée n'attend plus.
            Update::Status { task_id, state: TaskState::Starting, .. } if matches!(before, Some(TaskState::Closed | TaskState::Failed)) => {
                self.drop_questions(task_id);
            }
            _ => {}
        }
        if matches!(u, Update::Status { .. }) {
            self.note_turn(&about, before, stopped);
        }
        if let Some(activity) = record_activity(&self.activity, &u, before, crate::now_ms()) {
            self.activity = activity;
        }
        // Un morceau de réponse en flux n'a rien à garder : le stockage n'est pas relu à chaque morceau.
        if matches!(u, Update::Delta { .. }) && !adopted {
            self.changed_volatile(cx);
        } else {
            self.changed(cx);
        }
        cx.emit(AgentsEvent::Update(u.clone()));
        // Une proposition de plan proposée, remplacée ou périmée se relit au journal.
        self.observe_plan(&u, cx);

        match &u {
            // Une session archivée qui demande une décision revient : une attente n'est jamais cachée.
            Update::Card { card } => {
                if is_archived(&self.catalog, &card.task_id) {
                    self.restore_session(&card.task_id, cx);
                }
                // Un mode choisi pendant le tour vaut déjà pour ses demandes.
                self.answer_lifted(&card.task_id, cx);
            }
            // Le journal du coordinateur a bougé : un budget affiché suit.
            Update::PoolChanged { task_id, .. } => {
                if self.budgets.get(task_id).is_some_and(|b| b.pool.is_some()) {
                    self.load_budget(task_id, true, cx).detach();
                }
            }
            Update::Entries { task_id, entries, .. } => {
                self.reread_quotes(task_id, entries, cx);
                // Un événement `goal.*` : la carte d'objectif relit son état.
                if entries.iter().any(goal_entry) {
                    self.refresh_goal(task_id, cx).detach();
                }
                // `task.engine_changed` : la tâche est sur le moteur que dit le harness.
                self.observe_engine_change(task_id, entries, cx);
            }
            _ => {}
        }
        // La file de la session avance : fin de tour, carte tranchée.
        match &u {
            // Fin effective d'un tour : un échec pendant la pause d'un relais s'enregistre (US51).
            Update::Status { task_id, state, .. } if before != Some(*state) => {
                self.hold_paused_failure(task_id, cx);
                self.advance_queue(task_id, cx).detach();
            }
            Update::CardClosed { task_id, .. } | Update::QuestionClosed { task_id, .. } => self.advance_queue(task_id, cx).detach(),
            _ => {}
        }
        if let Update::Status { task_id, state, .. } = &u {
            let state = *state;
            let reopened = !matches!(state, TaskState::Closed | TaskState::Failed)
                && matches!(self.changes.get(task_id), Some(ChangesSlot::Released { .. }));
            if reopened {
                // Même si elle se referme aussitôt, une reprise périme le reçu précédent.
                self.changes.remove(task_id);
                self.load_changes(task_id, cx).detach();
            }
            // Un tour qui commence ou finit prend ou rend une place : l'occupation affichée suit.
            if before != Some(state) && self.places.view.is_some() {
                self.load_places(true, cx).detach();
            }
            // Fin de tour : des changements déjà chargés sont rechargés.
            // L'objectif aussi : sa consommation n'est publiée qu'à la fin du tour, après sa dernière
            // notice, et une session qui se ferme laisse un objectif en pause.
            if before != Some(state)
                && matches!(state, TaskState::Idle | TaskState::Closed | TaskState::Failed)
                && self.goals.get(task_id).is_some_and(|g| g.goal.is_some())
            {
                self.refresh_goal(task_id, cx).detach();
            }
            if !reopened && state == TaskState::Idle && before != Some(TaskState::Idle) && self.changes.contains_key(task_id) {
                self.load_changes(task_id, cx).detach();
            }
            // Le premier choix du travailleur est journalisé après son démarrage.
            // Son fil, déjà chargé, ne redemandera pas le modèle à l'ouverture.
            if before != Some(state)
                && matches!(state, TaskState::Idle | TaskState::Closed | TaskState::Failed)
                && self.worker_model_missing(task_id)
            {
                self.read_mode(task_id, cx).detach();
            }
            // Après un refus de quota, l'utilisateur peut choisir de continuer ailleurs.
            if matches!(before, Some(TaskState::Running | TaskState::Starting)) && matches!(state, TaskState::Idle | TaskState::Failed) {
                // Un changement de moteur annonce `starting` puis `idle` avant d'admettre le
                // message (comme pour `settle_echo`) : ce n'est pas la fin de son tour, son envoi
                // reste suivi jusqu'à sa réponse.
                let startup = before == Some(TaskState::Starting)
                    && self.echoes.get(task_id).is_some_and(|e| {
                        e.switching && !e.running_seen && self.rt.sent.get(task_id).is_some_and(|m| m.id == e.id)
                    });
                match self.tasks.get(task_id).and_then(|t| t.error.clone()) {
                    Some(error) => self.check_quota(task_id, &error, cx),
                    None if startup => {}
                    None => {
                        self.rt.sent.remove(task_id);
                        self.rt.admissions.remove(task_id);
                        self.rt.deferred_quota.remove(task_id);
                    }
                }
            }
            // Fin d'un tour : l'usage de son compte a bougé, son compteur le relit.
            if matches!(before, Some(TaskState::Running | TaskState::Starting))
                && matches!(state, TaskState::Idle | TaskState::Failed)
                && let Some(target) = self.session_usage(task_id)
            {
                let key = usage_key(&target);
                if meters_of(self.settings_engines(), &self.meter_accounts).iter().any(|m| m.key == key) {
                    self.load_usage(target, true, cx).detach();
                }
            }
        }
    }

    /// La notification est dans l'ordre des deltas. La réponse RPC peut arriver après
    /// le début du message suivant. Un appel délimite aussi le texte des anciens Bash.
    fn retire_bash_preview(&mut self, id: &str, entries: &[Value], cx: &mut Context<Self>) {
        let Some(log) = self.logs.get_mut(id) else { return };
        let Some(delta) = &log.delta else { return };
        let kind = match delta.kind {
            DeltaKind::Text => "text",
            DeltaKind::Reasoning => "reasoning",
        };
        let ended = entries.iter().filter(|entry| entry["role"] == "assistant")
            .filter_map(|entry| entry["content"].as_array()).flatten().any(|block| {
                block["type"] == "tool_use" || (block["type"] == kind
                    && block["text"].as_str().is_some_and(|text| text.trim().starts_with(delta.text.trim())))
            });
        if ended {
            log.delta = None;
            self.changed_volatile(cx);
        }
    }

    fn invalidate_transcript(&mut self, task_id: &str, seq: i64, cx: &mut Context<Self>) {
        self.rt.measured_turns.remove(task_id);
        self.rt.transcript_resets.insert(task_id.into(), seq);
        self.logs.entry(task_id.into()).or_default().loaded = false;
        self.load_transcript(task_id, true, cx).detach();
        if self.changes.contains_key(task_id) {
            self.load_changes(task_id, cx).detach();
        }
    }

    /// Un reçu ou une lecture peut annoncer une édition avant la notification,
    /// voire sans elle. Invalider les vues même si le nombre d’entrées reste le même.
    pub(in crate::store) fn accept_conversation_revision(&mut self, task_id: &str, revision: u64, cx: &mut Context<Self>) {
        if self.note_conversation_revision(task_id, revision) {
            let last = self.rt.transcript_resets.get(task_id).copied().unwrap_or_else(|| self.transcript_revision(task_id));
            self.invalidate_transcript(task_id, last.saturating_add(1), cx);
        }
    }

    fn refresh_bash_transcript(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.rt.loading_transcripts.contains_key(id) {
            self.rt.dirty_bash_transcripts.insert(id.to_string());
        } else {
            self.load_transcript(id, true, cx).detach();
        }
    }

    /// Charge le transcript d'une tâche (une fois, sauf `force`).
    pub fn load_transcript(&mut self, task_id: &str, force: bool, cx: &mut Context<Self>) -> Task<()> {
        if !force {
            if let Some((_, task)) = self.rt.loading_transcripts.get(task_id) {
                let task = task.clone();
                return cx.spawn(async move |_, _| task.await);
            }
            if self.logs.get(task_id).is_some_and(|l| l.loaded) {
                // La projection peut survivre au lien qui avait relu le choix.
                if self.tasks.get(task_id).is_some_and(|t| t.engine == "opencode")
                    && !self.rt.mode_reads.contains_key(task_id) && !self.rt.opencode_reads.contains_key(task_id)
                    && self.opencode_read_notice(task_id).is_some()
                {
                    return self.read_mode(task_id, cx);
                }
                return Task::ready(());
            }
        }
        self.rt.next_transcript_read += 1;
        let request = self.rt.next_transcript_read;
        let key = task_id.to_string();
        let generation = self.rt.generation;
        let client = Self::client(cx);
        let read = if self.is_bash() {
            client.bash_transcript_and_starts(task_id)
        } else {
            client.transcript(TaskCall::new(task_id)).map(|r| r.map(|entries| (entries, Vec::new(), None))).boxed()
        };
        let task_id = task_id.to_string();
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation || s.rt.loading_transcripts.get(&task_id).map(|r| r.0) != Some(request) {
                    return;
                }
                s.rt.loading_transcripts.remove(&task_id);
                if s.is_bash() && s.rt.dirty_bash_transcripts.remove(&task_id) {
                    s.load_transcript(&task_id, true, cx).detach();
                }
                match result {
                    Ok((entries, starts, fork_source)) => {
                        let bash = s.is_bash();
                        let editable = s.conversation_revision(&task_id).is_some();
                        let active = s.turn_active(&task_id);
                        let log = s.logs.entry(task_id.clone()).or_default();
                        // Une annulation ou un rétablissement retire des entrées. Une simple
                        // union les ressusciterait. Les entrées reçues depuis restent visibles.
                        if let Some(seq) = s.rt.transcript_resets.remove(&task_id) {
                            log.entries.retain(|entry| entry.seq > seq);
                            s.rt.transcript_revisions.insert(task_id.clone(), seq);
                        }
                        // Une séquence Bash est la position dans le tableau. Une annulation
                        // raccourcit le tableau et le message suivant peut reprendre sa place.
                        // Pendant une réponse sans édition, garder les entrées déjà arrivées.
                        if editable && (!active || !log.loaded) {
                            log.entries.clone_from(&entries);
                        } else {
                            merge_entries_into(&mut log.entries, &entries);
                        }
                        log.loaded = true;
                        if s.echoes.get(&task_id).is_some_and(|echo| entries.iter().any(|entry| {
                            entry.seq > echo.after_seq && entry.role == Role::User && if bash {
                                entry.content.iter().any(|b| b.message_text().is_some())
                            } else {
                                echo.id.strip_prefix("start:") == Some(task_id.as_str()) && entry.turn.is_none() && goal_entry(entry)
                            }
                        })) {
                            s.echoes.remove(&task_id);
                            s.release_stop(&task_id, cx);
                            // Le dernier Idle peut être arrivé avant cette relecture.
                            // C'est alors elle qui libère l'envoi suivant.
                            if !s.turn_active(&task_id) && s.queues.contains_key(&task_id) {
                                s.pump(&task_id, false, cx).detach();
                            }
                        }
                        if bash {
                            s.read_bash_quotes(&task_id, &entries, &starts, cx);
                        } else {
                            s.reread_quotes(&task_id, &entries, cx);
                        }
                        s.read_origin(&task_id, fork_source, cx);
                        s.changed(cx);
                        // Une session que la fenêtre n'a pas démarrée : son mode et son modèle sont au
                        // journal (celui de Bash depuis `composerProtocol`).
                        if !s.text_only() && s.meta.get(&task_id).is_none_or(|m| m.mode.is_none() || m.model.is_none()
                            || (m.engine.as_deref().is_some_and(|e| e != "opencode") && s.tasks.get(&task_id).is_some_and(|t| t.engine == "opencode"))) {
                            let mode = s.read_mode(&task_id, cx);
                            if s.reading_service() {
                                s.rt.pending_reads.push(mode.shared());
                            } else {
                                mode.detach();
                            }
                        }
                        if s.is_bash() {
                            if s.conversation_revision(&task_id).is_some() {
                                s.rewind_after_transcript(&task_id, cx);
                            }
                            return;
                        }
                        // Une session qui a eu un objectif : sa carte lit l'état que le journal en garde.
                        // Un objectif défini par `harness_goal_set` n'a ni message ni, avant son
                        // premier tour, de notice : la fenêtre qui l'a défini le relit aussi.
                        if entries.iter().any(goal_entry) || s.goals.contains_key(&task_id) || s.goal_tracks.contains_key(&task_id) {
                            s.refresh_goal(&task_id, cx).detach();
                        }
                        // Une session qui a changé de moteur : un retour en arrière se dit dans le fil.
                        if has_engine_change(&entries) {
                            s.load_engine_switches(&task_id, cx).detach();
                        }
                        s.rewind_after_transcript(&task_id, cx);
                        // La proposition de plan et une décision restée à vérifier sont relues.
                        s.reread_plan(&task_id, cx);
                        s.refresh_left_question(&task_id, cx).detach();
                    }
                    Err(e) if s.reading_service() => s.lose(e, None, cx),
                    Err(e) => Self::fail(cx, e),
                }
            });
        }).shared();
        self.rt.loading_transcripts.insert(key, (request, task.clone()));
        cx.spawn(async move |_, _| task.await)
    }

    fn turn_active(&self, task_id: &str) -> bool {
        self.tasks.get(task_id).is_some_and(|t| matches!(t.state, TaskState::Starting | TaskState::Running))
    }

    /// Échap vise aussi l'envoi que le fil affiche déjà avant le premier statut du harness.
    pub fn can_stop_turn(&self, task_id: &str) -> bool {
        self.turn_active(task_id)
            || self.echoes.contains_key(task_id)
            || self.following_stop(task_id).is_some()
            || self.queues.get(task_id).is_some_and(|q| q.stop_on_admission.is_some())
    }

    /// Le bouton se réarme dès qu'un nouveau message devient la cible d'Échap.
    pub fn stopping_turn(&self, task_id: &str) -> bool {
        (self.rt.user_stops.contains(task_id) || self.rt.stop_calls.contains_key(task_id))
            && self.following_stop(task_id).is_none()
    }

    /// Le Kernel publie `goal.created` comme un message utilisateur hors tour. Sur un
    /// identifiant neuf, cette entrée durable prouve l'admission avant même la réponse RPC.
    fn goal_start_in_thread(&self, task_id: &str) -> bool {
        self.logs.get(task_id).is_some_and(|log| log.entries.iter().any(|entry| {
            entry.turn.is_none() && entry.role == Role::User && goal_entry(entry)
        }))
    }

    fn stop_must_wait(&self, task_id: &str) -> bool {
        self.echoes.contains_key(task_id) || (self.rt.starting.contains(task_id) && !self.goal_start_in_thread(task_id))
    }

    /// Un arrêt différé (`stop_turn`) part quand le harness connaît la tâche et que son message
    /// est au transcript ; le tour déjà fini entre-temps, il n'y a plus rien à arrêter.
    pub(crate) fn release_stop(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if !self.rt.stop_after_start.contains(task_id) || self.stop_must_wait(task_id) {
            return;
        }
        self.rt.stop_after_start.remove(task_id);
        if self.turn_active(task_id) {
            // La file a déjà été suspendue au moment de l'Échap.
            self.stop_turn(task_id, false, cx).detach();
        } else {
            self.rt.user_stops.remove(task_id);
        }
    }

    /// Un message parti que le tour n'a jamais pris (arrêté avant de commencer) : il revient au
    /// brouillon de la session, devant ce qui y est déjà, avec une notification.
    fn restore_unsent(&mut self, task_id: &str, lost: &Echo, cx: &mut Context<Self>) {
        // Pour un envoi sans texte, la bulle affiche les noms des fichiers.
        // Reprendre le contenu original uniquement si son identifiant correspond.
        let sent = self.rt.sent.get(task_id).filter(|m| m.id == lost.id);
        let text = sent.map_or(lost.text.as_str(), |m| m.text.as_str());
        let files = sent.map_or(&[][..], |m| m.files.as_slice());
        if text.trim().is_empty() && files.is_empty() {
            return;
        }
        let drafts = crate::compose::drafts::DraftsStore::global(cx);
        // Une session Kernel ratée avant le premier message refuse toute réouverture.
        // Ne reprendre que son propre volet, sans changer le projet ni le texte d'un
        // brouillon réutilisé pendant le lancement. L'utilisateur décide du nouvel envoi.
        if let Some((slot, project)) = sent.and_then(|m| m.initial_draft.as_ref())
            && self.tasks.get(task_id).is_some_and(|t| t.state == TaskState::Failed)
            && self.view == View::Sessions && self.panes.iter().any(|id| id == task_id)
            && !self.keeps_draft(*slot) && self.draft_project(*slot).is_none()
            && !self.rt.starting_drafts.iter().any(|(id, other)| id != task_id && other == slot)
            && !drafts.read(cx).occupied(slot.key()) && !drafts.read(cx).occupied(task_id)
            && drafts.read(cx).correction_id(slot.key()).is_none()
        {
            let (slot, project) = (*slot, project.clone());
            let draft = crate::compose::drafts::Draft { text: text.to_owned(), files: files.to_vec() };
            drafts.update(cx, |d, cx| d.set_draft(slot.key(), draft, cx));
            self.assign_draft_project(slot, project);
            self.restore_draft(task_id, slot);
            Self::toast(cx, tr(
                "The session could not start. Review your draft and try again.",
                "La session n’a pas démarré. Vérifie ton brouillon et réessaie.",
            ), Tone::Warning);
            return;
        }
        drafts.update(cx, |d, cx| {
            let mut draft = d.draft(task_id);
            if !text.trim().is_empty() {
                draft.text = if draft.text.trim().is_empty() { text.to_string() } else { format!("{text}\n\n{}", draft.text) };
            }
            draft.files.splice(..0, files.iter().cloned());
            d.set_draft(task_id, draft, cx);
        });
        Self::toast(
            cx,
            tr(
                "The turn stopped before it started. Your message is back in the input field.",
                "Tour arrêté avant de commencer : ton message est revenu dans le champ.",
            )
            .to_string(),
            Tone::Info,
        );
    }

    /// Le mode d'autorisation et le modèle que le harness tient pour `task_id`, lus au journal
    /// (mode : `task.mode_changed`, sinon `task.created` ; modèle : le dernier `task.model_selected`
    /// de son moteur ou `turn.queued_by_user` qui en porte un) : après un redémarrage, les
    /// sélecteurs disent leur nom plutôt que « Mode inconnu » ou « Modèle ». Rien n'est remplacé si
    /// la fenêtre le connaît entre-temps ; illisible : inconnu.
    pub(crate) fn read_mode(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        let generation = self.rt.generation;
        let Some(target) = self.tasks.get(task_id).cloned() else { return Task::ready(()) };
        self.rt.next_mode_read += 1;
        let ticket = self.rt.next_mode_read;
        self.rt.mode_reads.insert(task_id.into(), ticket);
        let engine = &target.engine;
        if engine == "opencode" {
            self.rt.opencode_reads.entry(task_id.into()).or_default().session_default = false;
        }
        let key = self.preview.task_key();
        let read = Self::client(cx).journal(JournalCall {
            limit: 200,
            kinds: Some(vec![
                "task.created".into(),
                "task.mode_changed".into(),
                "task.model_selected".into(),
                "turn.queued_by_user".into(),
                "task.engine_changed".into(),
                format!("engine.{engine}.model_not_restored"),
            ]),
            task_id: Some(task_id.to_string()),
            ..Default::default()
        });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation || s.rt.mode_reads.get(&target.task_id) != Some(&ticket) {
                    return;
                }
                s.rt.mode_reads.remove(&target.task_id);
                let Ok(mut events) = result else {
                    if target.engine == "opencode" {
                        s.changed(cx);
                    }
                    return;
                };
                s.preview.remember(key, &events, cx);
                // Un message ne dit pas son moteur : seuls comptent ceux d'après le dernier changement.
                if let Some(switched) = events.iter().filter(|e| e.kind == "task.engine_changed").map(|e| e.seq).max() {
                    events.retain(|e| e.kind != "turn.queued_by_user" || e.seq > switched);
                }
                if s.apply_mode(&target, &events) || target.engine == "opencode" {
                    s.changed(cx);
                }
            });
        })
    }

    /// La découverte, l’abonnement et la lecture du mode consultent déjà la création.
    /// La première création vérifiée fait foi pour toute la connexion.
    pub(super) fn remember_kernel_roles(&mut self, events: &[JournalEvent]) -> bool {
        if self.is_bash() {
            return false;
        }
        let mut changed = false;
        for event in events.iter().filter(|e| e.kind == "task.created") {
            if !self.rt.kernel_roles.contains_key(&event.task_id)
                && let Some(task) = self.tasks.get(&event.task_id)
                && let Some(role) = KernelRole::read(task, event)
            {
                self.rt.kernel_roles.insert(event.task_id.clone(), role);
                changed = true;
            }
        }
        changed
    }

    fn worker_model_missing(&self, id: &str) -> bool {
        self.worker_session(id)
            && self.tasks.get(id).is_some_and(|task| !task.engine.is_empty()
                && self.meta.get(id).is_none_or(|m| m.model.is_none() || m.engine.as_ref().is_some_and(|e| *e != task.engine)))
    }

    fn apply_mode(&mut self, target: &TaskView, events: &[JournalEvent]) -> bool {
        let task_id = &target.task_id;
        if self.tasks.get(task_id).is_none_or(|task| task.engine != target.engine || task.instance != target.instance
            || task.account != target.account || task.repo != target.repo)
            || events.iter().any(|e| e.task_id != *task_id)
        {
            return false;
        }
        let engine = &target.engine;
        let mode = journaled_mode(events);
        let model = journaled_model(events, engine);
        if engine == "opencode" {
            self.rt.opencode_reads.entry(task_id.clone()).or_default().session_default =
                model.is_none() && !events.iter().any(|e| e.kind == "engine.opencode.model_not_restored");
        }
        let mut changed = self.remember_kernel_roles(events);
        let meta = self.meta.entry(task_id.clone()).or_default();
        if let Some(mode) = mode.filter(|_| meta.mode.is_none()) {
            meta.mode = Some(mode);
            changed = true;
        }
        // Retenus pour un autre moteur (la session en a changé) : ceux de son moteur les remplacent.
        let other = meta.engine.as_deref().is_some_and(|e| e != engine.as_str());
        if let Some(choice) = model.filter(|_| meta.model.is_none() || other) {
            meta.model = Some(choice.model);
            meta.effort = if other { choice.effort } else { meta.effort.take().or(choice.effort) };
            meta.fast = if other { choice.fast } else { meta.fast.take().or(choice.fast) };
            meta.engine = Some(engine.clone());
            changed = true;
        }
        // Un choix devenu le mode tenu n'en est plus un.
        if let Some(mode) = mode
            && self.mode_choice.get(task_id) == Some(&mode)
        {
            self.mode_choice.remove(task_id);
        }
        changed
    }

    pub fn refreshing_changes(&self, task_id: &str) -> bool {
        self.rt.loading_changes.contains_key(task_id)
    }

    /// Un reçu ne vaut que pour la copie fermée dont il porte le chemin. Reprendre le
    /// travail invalide aussitôt cette indication, avant même la prochaine lecture Git.
    pub fn released_copy(&self, id: &str) -> Option<bool> {
        let ChangesSlot::Released { origin, remade, managed, .. } = self.changes.get(id)? else { return None };
        (self.session_closed(id) && self.tasks.get(id)?.repo == *origin
            && if self.is_bash() { managed.is_some() && self.managed_release_host() } else { managed.is_none() })
            .then_some(*remade)
    }

    /// Un reçu vérifié prime sur le dossier. À la réouverture d’Inser, la
    /// première lecture de Changements retrouve le reçu avant toute lecture de la copie.
    pub(super) fn closed_copy_unavailable(&self, id: &str) -> bool {
        if !self.session_closed(id) {
            return false;
        }
        let linked = self.meta.get(id).and_then(|m| m.placement) == Some(Placement::Worktree);
        if !(self.works_in_copy(id) || linked && (!self.is_bash() || self.managed_release_host())) {
            return false;
        }
        match self.changes.get(id) {
            None | Some(ChangesSlot::Loading { data: None }) => self.harness_offers("harness_changes"),
            Some(ChangesSlot::Released { .. } | ChangesSlot::Error { .. }) => true,
            Some(ChangesSlot::Ready { data } | ChangesSlot::Loading { data: Some(data) }) => data.state == ChangesState::FolderMissing,
        }
    }

    pub fn copy_file_notice(&self, id: &str) -> Option<String> {
        if let Some(remade) = self.released_copy(id) {
            return Some(crate::review::actions::release::released_text(remade));
        }
        self.closed_copy_unavailable(id).then(|| {
            if self.refreshing_changes(id) {
                tr("Checking worktree…", "Vérification de la copie…")
            } else {
                tr("This worktree is unavailable. Refresh Changes to check it again.",
                    "Cette copie est indisponible. Actualise les changements pour la vérifier à nouveau.")
            }.into()
        })
    }

    pub(crate) fn record_release(&mut self, id: &str, receipt: &crate::harness::release::ReleaseReceipt, cx: &mut Context<Self>) -> bool {
        !self.is_bash() && self.works_in_copy(id) && self.remember_release(id, &receipt.path, receipt, None, cx)
    }

    pub(crate) fn record_linked_release(&mut self, id: &str, checked: crate::review::actions::release::LinkedRelease, cx: &mut Context<Self>) -> bool {
        let managed = match (self.is_bash(), checked.managed) {
            (true, Some(creation)) if self.managed_release_current(cx) && checked.origin != checked.receipt.path
                && crate::review::folder::local_folder_path(&checked.receipt.path) => {
                let Some(proof) = crate::harness::managed::ManagedRelease::new(id, creation, &checked.receipt) else { return false };
                Some(Box::new(proof))
            }
            (false, None) => None,
            _ => return false,
        };
        self.remember_release(id, &checked.origin, &checked.receipt, managed, cx)
    }

    fn remember_release(
        &mut self, id: &str, origin: &str, receipt: &crate::harness::release::ReleaseReceipt,
        managed: Option<Box<crate::harness::managed::ManagedRelease>>, cx: &mut Context<Self>,
    ) -> bool {
        if !self.session_closed(id) || receipt.receipt.trim().is_empty()
            || receipt.path.is_empty() || self.tasks.get(id).is_none_or(|task| task.repo != origin)
        {
            return false;
        }
        // Une lecture lancée avant la libération ne doit plus réafficher ses fichiers.
        self.rt.loading_changes.remove(id);
        self.rt.measured_turns.remove(id);
        crate::review::files::TaskFiles::global(cx).update(cx, |f, cx| f.forget(id, cx));
        self.changes.insert(id.into(), ChangesSlot::Released {
            origin: origin.into(), path: receipt.path.clone(), remade: receipt.checkpoint.is_some(), managed,
        });
        self.changed(cx);
        true
    }

    /// Charge les changements d'une tâche (`harness_changes`) ; la dernière lecture reste pendant la relecture.
    pub fn load_changes(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        // Bash ne connaît la session qu'une fois démarrée : lue alors, pas refusée avant.
        if !self.session_connected(task_id) || (self.is_bash() && self.rt.starting.contains(task_id)) {
            return Task::ready(());
        }
        let generation = self.rt.generation;
        self.rt.next_changes_read = self.rt.next_changes_read.wrapping_add(1);
        let request = self.rt.next_changes_read;
        self.rt.loading_changes.insert(task_id.to_string(), request);
        // Pendant une nouvelle lecture Git, garder l'avertissement Bash en place
        // jusqu'à la réponse, même sans dernier diff à afficher.
        if self.released_copy(task_id).is_none() && (!self.is_bash() || !matches!(self.changes.get(task_id), Some(ChangesSlot::Error { .. }))) {
            let data = self.changes.remove(task_id).and_then(ChangesSlot::into_data);
            self.changes.insert(task_id.to_string(), ChangesSlot::Loading { data });
        }
        self.changed(cx);
        let client = Self::client(cx);
        let origin = self.tasks.get(task_id).map(|t| t.repo.clone());
        // Une relecture déclenchée par la reprise peut finir après une fermeture
        // immédiate. Elle ne doit pas réactiver le reçu du cycle précédent.
        let closed_at_read = self.session_closed(task_id);
        let read = if self.can_measure_turns(&client, cx) {
            client.bash_changes(TaskCall::new(task_id))
        } else {
            client.changes(TaskCall::new(task_id)).map(|r| r.map(|data| (data, None))).boxed()
        };
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let (result, turns) = match read.await {
                Ok((data, turns)) => (Ok(data), turns),
                Err(error) => (Err(error), None),
            };
            let turns = if let (Some(index), Some(origin)) = (turns, origin.as_deref())
                && this.read_with(cx, |s, cx| {
                    generation == s.rt.generation && s.rt.loading_changes.get(&task_id) == Some(&request)
                        && s.can_measure_turns(&client, cx)
                }).unwrap_or(false)
            {
                crate::review::folder::verified_bash_folder(&client, &task_id, origin).await
                    .map(|proof| MeasuredTurns { index, proof })
            } else {
                None
            };
            // Après relance le dialogue n'existe plus. Seul un reçu du même hôte, pour
            // ce dossier absent, distingue une libération d'une suppression accidentelle.
            let receipt = if closed_at_read && let Ok(data) = &result
                && data.state == ChangesState::FolderMissing
                && this.read_with(cx, |s, _| {
                    generation == s.rt.generation && s.rt.loading_changes.get(&task_id) == Some(&request)
                        && s.session_closed(&task_id) && s.works_in_copy(&task_id)
                        && s.tasks.get(&task_id).is_some_and(|task| task.repo == data.repo)
                }).unwrap_or(false)
                && let Some(check) = cx.update(|cx| crate::review::actions::release::read_release_receipt(&task_id, &data.repo, cx))
            {
                // Un reçu illisible ne masque jamais l'alerte d'origine.
                check.await.ok().flatten()
            } else {
                None
            };
            // Une copie liée laisse ses points dans le projet. Même un diff lisible et vide
            // ne dit pas si le dossier de travail du coordinateur existe encore.
            let linked = if closed_at_read && receipt.is_none() && let Some(origin) = origin
                && this.read_with(cx, |s, _| {
                    generation == s.rt.generation && s.rt.loading_changes.get(&task_id) == Some(&request)
                        && s.session_closed(&task_id) && !s.works_in_copy(&task_id)
                        && if s.is_bash() {
                            s.managed_release_host() && s.meta.get(&task_id).and_then(|m| m.placement) == Some(Placement::Worktree)
                        } else {
                            result.as_ref().ok().is_none_or(|data| data.repo == origin)
                        }
                }).unwrap_or(false)
            {
                crate::review::actions::release::linked_release(&task_id, &origin, None, None, cx).await
            } else {
                None
            };
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation || s.rt.loading_changes.get(&task_id) != Some(&request) {
                    return;
                }
                if receipt.as_ref().is_some_and(|r| s.record_release(&task_id, r, cx))
                    || linked.is_some_and(|checked| s.record_linked_release(&task_id, checked, cx))
                {
                    return;
                }
                s.rt.loading_changes.remove(&task_id);
                let turns = turns.filter(|m| s.can_measure_turns(&client, cx) && result.as_ref().is_ok_and(|data| {
                    data.state == ChangesState::Ready
                        && s.tasks.get(&task_id).is_some_and(|task| m.matches(&task_id, &task.repo, &data.repo))
                }));
                // Une annulation dans la conversation peut changer les tours visibles
                // sans changer un seul octet sur le disque.
                if s.rt.measured_turns.get(&task_id) != turns.as_ref() {
                    s.rt.changes_revisions.insert(task_id.clone(), request);
                    if let Some(turns) = turns {
                        s.rt.measured_turns.insert(task_id.clone(), turns);
                    } else {
                        s.rt.measured_turns.remove(&task_id);
                    }
                }
                let slot = match result {
                    Ok(data) => {
                        // Le même checkpoint peut donner un autre aperçu (troncature, reprise…).
                        // Comparer ici, une fois par réponse acceptée, sans dupliquer les lignes.
                        if s.changes.get(&task_id).and_then(ChangesSlot::data) != Some(&data) {
                            s.rt.changes_revisions.insert(task_id.clone(), request);
                        }
                        ChangesSlot::Ready { data }
                    }
                    Err(error) if s.is_bash() && error == "Managed worktree: released" => {
                        // Le diagnostic seul ne vaut jamais reçu ni autorisation de recréer la copie.
                        crate::review::files::TaskFiles::global(cx).update(cx, |f, cx| f.forget(&task_id, cx));
                        ChangesSlot::Error { error: tr(
                            "Bash couldn’t verify the release receipt. Check this session again.",
                            "Bash n’a pas pu vérifier le reçu de libération. Vérifie à nouveau cette session.",
                        ).into(), data: None }
                    }
                    Err(error) => ChangesSlot::Error { error, data: s.changes.remove(&task_id).and_then(ChangesSlot::into_data) },
                };
                s.changes.insert(task_id, slot);
                s.changed(cx);
            });
        })
    }

    fn machine_model_description(&self, engine: &str) -> Option<(String, bool)> {
        // Les deux pilotes OpenCode peuvent nommer différemment un même modèle local.
        // Seul le catalogue du pilote qui recevra le message fait foi pour ses identifiants.
        if !self.is_bash() || engine == "opencode" { return None }
        let provider = &self.engines.iter().find(|e| e.id == engine)?.provider;
        let fast = self.bash_composer && matches!(provider.as_str(), "claude" | "chatgpt");
        self.machine_engines.iter().find(|e| e.provider == *provider && !e.is_api()).map(|e| (e.id.clone(), fast))
    }

    fn finish_model_read(&mut self, key: &str, generation: u64) -> bool {
        generation == self.rt.generation && self.rt.loading_models.remove(key)
    }

    /// Charge le catalogue d'un moteur (une fois, sauf `force`), sur `instance` si elle est donnée.
    pub fn load_models(&mut self, engine: &str, force: bool, instance: Option<&str>, cx: &mut Context<Self>) -> Task<()> {
        let key = catalog_key(engine, instance);
        if self.epoch != self.rt.generation || engine.is_empty() || self.rt.loading_models.contains(&key) || (!force && self.models.contains_key(&key)) {
            return Task::ready(());
        }
        // Sous Bash, les moteurs (les siens et ceux du Kernel à côté) disent qui décrit les modèles.
        // Une session rouverte au démarrage les demande avant : le rendu qui suit leur arrivée
        // relance cette lecture, au lieu de garder la liste de noms de Bash.
        if self.is_bash() && self.engines.is_empty() {
            return Task::ready(());
        }
        self.rt.loading_models.insert(key.clone());
        let generation = self.rt.generation;
        if force {
            self.models.remove(&key);
            self.model_errors.remove(&key);
            self.changed(cx);
        }
        let engine_id = engine.to_string();
        // Un moteur des réglages que Bash ne connaît pas sous ce nom (`claude`, `openrouter`).
        let beside = self.is_bash() && !self.engines.iter().any(|e| e.id == engine) && self.settings_engines().iter().any(|e| e.id == engine);
        // Quand les deux catalogues correspondent, le Kernel décrit aussi les efforts.
        let described = self.machine_model_description(engine);
        // Sans instance nommée, le harness lit le catalogue sur le seul compte principal et le refuse
        // s'il n'est pas connecté. Son instance principale porte le nom du moteur : nommée, elle
        // retombe sur le login du CLI, comme une session.
        let known = if beside { self.settings_engines() } else { &self.engines };
        let main = || known.iter().any(|e| e.id == engine && e.accounts).then_some(engine);
        let call = ModelsCall {
            engine: engine.to_string(),
            account: None,
            instance: instance.filter(|i| !i.is_empty()).or_else(main).map(str::to_string),
        };
        let client = Self::client(cx);
        let described = described.map(|(id, fast)| (client.machine_models(ModelsCall { engine: id.clone(), account: None, instance: Some(id) }), fast));
        let read = if beside { client.machine_models(call) } else { client.models(call) };
        cx.spawn(async move |this, cx| {
            let result = match described {
                // Illisible chez le Kernel : la liste de Bash.
                Some((described, fast)) => match described.await {
                    Ok(models) if !models.is_empty() => Ok(crate::harness::bash_models(models, fast)),
                    _ => read.await,
                },
                None => read.await,
            };
            let _ = this.update(cx, |s, cx| {
                if !s.finish_model_read(&key, generation) {
                    return;
                }
                match result {
                    Ok(list) => {
                        s.models.insert(key, crate::model_visibility::catalog_models(&engine_id, list));
                    }
                    Err(e) => {
                        // Catalogue indisponible : liste vide (pas de nouvel essai à chaque rendu).
                        s.models.insert(key.clone(), Vec::new());
                        s.model_errors.insert(key, e.clone());
                        // Moteur pas encore installé ou connecté : le sélecteur et sa page le
                        // disent, sans alerte à chaque démarrage. Claude garde la sienne.
                        if force || matches!(engine_id.as_str(), "claude" | "claude-bash") {
                            Self::fail(cx, e);
                        }
                    }
                }
                s.changed(cx);
            });
        })
    }

    /// Retient le modèle et l'effort des prochains messages d'une tâche : ceux du moteur choisi
    /// pour le prochain message s'il y en a un (`choose_engine`), sinon ceux de la session.
    pub fn choose(&mut self, task_id: &str, choice: TurnChoice, cx: &mut Context<Self>) {
        if self.choose_for_engine(task_id, &choice) {
            self.changed(cx);
            return;
        }
        let engine = self.tasks.get(task_id).map(|t| t.engine.clone());
        let meta = self.meta.entry(task_id.to_string()).or_default();
        // Ceux d'un autre moteur ne valent plus rien ici, mode rapide compris.
        if engine.is_some() && meta.engine.is_some() && meta.engine != engine {
            meta.fast = None;
        }
        meta.model = choice.model;
        meta.effort = choice.effort;
        if let Some(fast) = choice.fast {
            meta.fast = fast;
        }
        if engine.is_some() {
            meta.engine = engine;
        }
        self.changed(cx);
    }

    /// Vérification de dernière minute, y compris pour un message de la file.
    /// Une reprise Kernel sans mode explicite peut tout de même nommer un modèle.
    fn check_mode(
        &self,
        mode: Option<PermissionMode>,
        engine: &str,
        instance: Option<&str>,
        model: Option<&str>,
    ) -> Result<(), String> {
        self.check_policy(mode, engine, instance)?;
        if self.is_bash() && self.rt.bash_unavailable {
            return Err(tr(
                "Bash cannot isolate this turn. Its sandbox is unavailable (Bubblewrap and user namespaces on Linux, Seatbelt on macOS).",
                "Bash ne peut pas isoler ce tour : son bac à sable est indisponible (Bubblewrap et les espaces de noms utilisateur sous Linux, Seatbelt sous macOS).",
            )
            .into());
        }
        if self.is_bash() && self.engines.iter().any(|e| e.id == engine && e.enabled == Some(false)) {
            return Err(tr(
                "This engine is unavailable on the Bash host. Choose an installed engine.",
                "Ce moteur est indisponible sur l’hôte Bash. Choisis un moteur installé.",
            )
            .into());
        }
        let key = catalog_key(engine, instance);
        let catalog = self.models.get(&key);
        let selected = catalog.and_then(|models| match model {
            Some(id) => crate::model_choice::selected_model(models, id),
            None => models.first(),
        });
        if engine == "opencode" && model.is_some_and(|id| !id.is_empty()) {
            if self.rt.loading_models.contains(&key) || (catalog.is_none() && self.harness_offers("harness_models")) {
                return Err(tr(
                    "Wait for this host’s OpenCode models to load, then try again.",
                    "Attends le chargement des modèles OpenCode de cet hôte, puis réessaie.",
                ).into());
            }
            if catalog.is_some() && selected.is_none() {
                return Err(tr(
                    "The selected OpenCode model is unavailable on this host. Choose another model.",
                    "Le modèle OpenCode choisi est indisponible sur cet hôte. Choisis un autre modèle.",
                ).into());
            }
        }
        let modes = selected.map(|m| m.modes.as_slice());
        if let Some(mode) = mode && !crate::defaults::mode_offered(mode, modes) {
            return Err(tr_format!(
                "{} mode is unavailable. Choose a different mode or model.",
                "Le mode {} est indisponible. Choisis un autre mode ou change de modèle.",
                mode.label()
            ));
        }
        Ok(())
    }

    pub(super) fn check_turn_mode(
        &self,
        id: &str,
        mode: Option<PermissionMode>,
        choice: Option<&TurnChoice>,
        engine: Option<&str>,
    ) -> Result<(), String> {
        let Some(task) = self.tasks.get(id) else { return Err(tr_format!("Unknown session: {id}", "Session inconnue : {id}")) };
        let target = engine.unwrap_or(&task.engine);
        if target.trim().is_empty() {
            return Err(engine_required().into());
        }
        let meta = self.meta.get(id);
        let mode = mode.or_else(|| meta.and_then(|m| m.mode));
        if self.is_bash() && mode.is_none() {
            return Err(tr("Choose a permission mode before continuing this Bash session.", "Choisis un mode d’autorisation avant de poursuivre cette session Bash.").into());
        }
        let instance = (target == task.engine && task.instance != task.engine
            && self.engines.iter().any(|e| e.id == target && e.is_api()))
            .then_some(task.instance.as_str());
        // Comme à l'envoi, sans changement de destination, un choix vide reprend le modèle du fil.
        let model = match choice {
            Some(c) if engine.is_some() || c.model.is_some() => c.model.as_deref(),
            _ => meta.filter(|m| m.engine.as_deref().is_none_or(|e| e == target)).and_then(|m| m.model.as_deref()),
        };
        self.check_mode(mode, target, instance, model)
    }

    pub(crate) fn resume_workers(&self, task_id: &str, engine: &str, cx: &mut App) -> Option<bool> {
        let workers = crate::defaults::TaskDefaultsStore::global(cx).read(cx).defaults.workers
            && self.worker_engine_issue(engine).is_none()
            && !is_side(&self.catalog, task_id);
        let placement = self.meta.get(task_id).and_then(|m| m.placement);
        crate::defaults::workers_for(workers, placement, self.blocks_worker_start(task_id))
    }

    /// Un tour sur la tâche : `harness_send`, ou `harness_resume` pour une tâche fermée ou en
    /// échec, avec la clé d'idempotence `key`. `engine` : un autre moteur pour ce message
    /// (`choice` est alors le sien), ou le même sur un autre compte (`account`, jamais sans
    /// `engine`) ; jamais nommé sans `engineSwitchProtocol` (voir `store::engine`). Rend le refus
    /// du harness tel quel.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn send_turn(
        &mut self,
        task_id: &str,
        consigne: String,
        attachments: Vec<AttachmentInput>,
        mode: Option<PermissionMode>,
        choice: Option<TurnChoice>,
        engine: Option<String>,
        account: Option<String>,
        key: Option<String>,
        relay: Option<inser_core::harness::RelayAccount>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        self.send_turn_from(task_id, consigne, attachments, mode, choice, engine, account, key, relay, None, true, None, cx)
    }

    /// [`Self::send_turn`] ; `origin` : le client MCP qui a écrit ce message (US90), envoyé
    /// seulement si l'hôte l'annonce, sur `harness_send` comme sur `harness_resume`. `attended` :
    /// écrit dans la fenêtre, où une personne répond aux cartes ; jamais avec une origine.
    /// `after` : le dernier tour lu par qui l'envoie ; l'hôte refuse le message s'il y en a un autre.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn send_turn_from(
        &mut self,
        task_id: &str,
        consigne: String,
        attachments: Vec<AttachmentInput>,
        mode: Option<PermissionMode>,
        choice: Option<TurnChoice>,
        engine: Option<String>,
        account: Option<String>,
        key: Option<String>,
        relay: Option<inser_core::harness::RelayAccount>,
        origin: Option<MessageOrigin>,
        attended: bool,
        after: Option<u32>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        if self.turn_edit_busy(task_id) {
            return Task::ready(Err(tr("Read the edited thread again before sending.","Relis le fil modifié avant d’envoyer.").into()));
        }
        if let Some(reason) = self.read_only_service() {
            return Task::ready(Err(reason.to_owned()));
        }
        let Some(task) = self.tasks.get(task_id).cloned() else {
            return Task::ready(Err(tr_format!("Unknown session: {task_id}", "session inconnue : {task_id}")));
        };
        // Un harness qui ne l'annonce pas ignorerait `engine` : le message partirait sur un moteur
        // que l'utilisateur n'a pas choisi, avec le modèle d'un autre.
        // Même si la session a rejoint le compte entre-temps, nommer explicitement la
        // destination du relais et ne reprendre aucune instance mémorisée.
        let (engine, account) = match &relay {
            Some(to) => (Some(to.engine.clone()), to.account.clone()),
            None => (engine, account.filter(|a| !a.is_empty())),
        };
        let account = account.filter(|_| engine.is_some());
        let moves = |e: &String| *e != task.engine || account.as_deref().is_some_and(|a| a != account_id(task.account.as_deref()));
        let switch = engine.clone().filter(|e| relay.is_some() || moves(e));
        if switch.is_some() && !self.engine_switch_offered() {
            return Task::ready(Err(engine_switch_update().to_string()));
        }
        let target = switch.clone().unwrap_or_else(|| task.engine.clone());
        let meta = self.meta.get(task_id).cloned().unwrap_or_default();
        // Retenus pour la session, s'ils sont de son moteur.
        let kept = meta.choice_for(&task.engine);
        // Une correction, un relais ou un client MCP ne nomme aucun modèle. Les deux harness gardent alors celui de la
        // session : l'oublier ici ferait montrer au compositeur le premier du catalogue pendant qu'un autre tourne.
        let unnamed = target == task.engine && choice.as_ref().is_some_and(|c| c.model.is_none());
        let choice = choice.filter(|_| !unnamed || switch.is_some());
        // Après : le modèle vérifié est celui qui part.
        if let Err(reason) = self.check_turn_mode(task_id, mode, choice.as_ref(), engine.as_deref()) {
            return Task::ready(Err(reason));
        }
        // Bash demande le mode à chaque tour. Même une reprise exige sa valeur.
        let permission_mode = if self.is_bash() {
            if (self.text_only() && !attachments.is_empty()) || (attachments.is_empty() && consigne.trim().is_empty()) {
                return Task::ready(Err(tr(
                    "Bash accepts text only. Remove attachments to continue.",
                    "Bash accepte uniquement un message texte sans pièce jointe.",
                )
                .into()));
            }
            mode.or(meta.mode)
        } else {
            // Le mode retenu est noté à l'admission, avant que le moteur ne l'applique : le mode
            // confirmé d'un relais part toujours avec lui (US51).
            mode.filter(|m| relay.is_some() || Some(*m) != meta.mode)
        };
        let model = match &choice {
            Some(c) => c.model.clone(),
            None => kept.model.clone(),
        };
        let effort = match &choice {
            Some(c) => c.effort.clone(),
            None => kept.effort.clone(),
        };
        let fast = match choice.as_ref().and_then(|c| c.fast.clone()) {
            Some(f) => f,
            // Un autre moteur ne reprend pas le mode rapide de celui-ci.
            None if switch.is_some() => None,
            None => kept.fast.clone().flatten(),
        };
        let retained = if unnamed { kept } else { TurnChoice { model: model.clone(), effort: effort.clone(), fast: Some(fast.clone()) } };
        // Écrit dans la fenêtre (aucun client MCP, même sans origine annoncée par l'hôte).
        let actor = match &key {
            Some(key) if key.starts_with(crate::nearby::DEVICE_KEY) => Some(crate::harness::AuditActor::Device),
            _ => (!attended || origin.is_some()).then_some(crate::harness::AuditActor::Mcp),
        };
        let attended = (attended && origin.is_none()).then_some(true);
        let turn = TurnFields {
            consigne,
            attachments,
            model: model.clone(),
            effort: effort.clone(),
            fast: fast.clone().filter(|f| !f.is_empty()),
            permission_mode,
            origin: self.origin_to_send(origin),
            attended,
        };
        let client = self.client_for(actor, cx);
        let measure = relay.is_none() && !task.repo.is_empty() && self.can_measure_turns(&client, cx);
        let client = match relay {
            Some(to) => client.for_relay(to),
            None => client,
        };
        let task_id = task_id.to_string();
        let revision = self.conversation_revision(&task_id);
        if revision.is_some() && self.rt.transcript_resets.contains_key(&task_id) {
            return Task::ready(Err(changed_conversation_notice().into()));
        }
        let call: HarnessFuture<(Option<TaskView>, Option<u64>)> =
            if matches!(task.state, TaskState::Closed | TaskState::Failed) {
                let workers = self.resume_workers(&task_id, &target, cx);
                // Rouverte sur un autre moteur : le changement par reprise du harness, son compte et
                // son instance résolus par lui, sauf le compte choisi ici.
                let (account, instance) = match &switch {
                    Some(_) => (account.clone(), None),
                    // Instance inconnue (tâche relue du journal sans elle) : le harness la résout.
                    None => (task.account.clone(), Some(task.instance.clone()).filter(|i| !i.is_empty())),
                };
                let resume = ResumeCall {
                    turn,
                    idempotency_key: key,
                    expected_turn: after,
                    task_id: task_id.clone(),
                    engine: target.clone(),
                    account,
                    instance,
                    workers,
                };
                if self.is_bash() {
                    let request = if self.released_by_bash(&task_id) {
                        let Some(proof) = self.verified_resume(&task_id, cx) else {
                            return Task::ready(Err(crate::harness::managed::recheck().into()));
                        };
                        proof.resume(&client, resume, task.repo, self.bash_npm_registry, revision, measure)
                    } else {
                        client.bash_resume(resume, task.repo, self.bash_npm_registry, revision, measure)
                    };
                    request.map(|r| r.map(|(view, revision)| (Some(view), revision))).boxed()
                } else {
                    client.resume(resume).map(|r| r.map(|view| (Some(view), None))).boxed()
                }
            } else {
                // Sans compte choisi, le harness prend celui que la tâche a eu sur ce moteur, sinon son
                // défaut ; l'instance suit toujours le compte.
                let account = account.clone().filter(|_| switch.is_some());
                let send = SendCall { turn, idempotency_key: key, expected_turn: after, task_id: task_id.clone(), engine: switch.clone(), account, instance: None };
                if self.is_bash() {
                    client.bash_send(send, self.bash_npm_registry, revision, measure).map(|r| r.map(|revision| (None, revision))).boxed()
                } else {
                    client.send(send).map(|r| r.map(|_| (None, None))).boxed()
                }
            };
        let generation=self.rt.generation;
        cx.spawn(async move |this, cx| {
            let (view, received_revision) = match call.await {
                Err(reason) if bash_conversation_changed(&reason) => {
                    let _ = this.update(cx, |s, cx| {
                        if s.rt.generation == generation && revision.is_some() && s.conversation_revision(&task_id) == revision
                            && !s.turn_edit_busy(&task_id)
                        {
                            // Si la notification a été perdue, le tableau des messages
                            // ne permet pas de retrouver la nouvelle révision à lui seul.
                            s.read_history(&task_id, cx).detach();
                        }
                    });
                    return Err(reason);
                }
                result => result?,
            };
            this.update(cx, |s, cx| {
                if s.rt.generation!=generation {return;}
                s.turn_edit_departed(&task_id);
                if let Some(view) = view {
                    let state = s.tasks.get(&task_id).map(|t| t.state).unwrap_or(view.state);
                    s.tasks.insert(task_id.clone(), TaskView { state, ..view });
                }
                // Le moteur choisi est parti : le harness le tient (le moteur affiché suit sa notice).
                if let Some(engine) = &switch {
                    if s.is_bash() && let Some(view) = s.tasks.get_mut(&task_id) {
                        view.engine = engine.clone();
                        view.instance = engine.clone();
                        // Sans compte choisi, l'autre moteur tourne sur le login de son CLI.
                        view.account = account.clone();
                    }
                    s.settle_engine_choice(&task_id, engine, account.as_deref());
                }
                if let Some(received) = received_revision {
                    s.accept_conversation_revision(&task_id, received, cx);
                } else if revision.is_some() && s.rt.conversation_revisions.get(&task_id).copied() == revision {
                    // Bash ne renvoie plus de révision après un changement de moteur,
                    // de compte ou un tour contenant une pièce jointe.
                    s.rt.conversation_revisions.remove(&task_id);
                }
                let meta = s.meta.entry(task_id.clone()).or_default();
                meta.engine = Some(target);
                (meta.model, meta.effort, meta.fast) = (retained.model, retained.effort, retained.fast.flatten());
                if let Some(m) = permission_mode {
                    meta.mode = Some(m);
                }
                // Le mode choisi est parti : le harness le tient désormais.
                if mode.is_some() && s.mode_choice.get(&task_id).copied() == mode {
                    s.mode_choice.remove(&task_id);
                }
                s.changed(cx);
            })
            .map_err(|e| e.to_string())
        })
    }

    /// Crée une tâche ; rend son id, ou `None` si le harness a refusé.
    pub fn start_task(&mut self, task: NewTask, cx: &mut Context<Self>) -> Task<Option<String>> {
        self.begin_task(task, cx).1
    }

    /// Crée une tâche et rend tout de suite son id : la vue provisoire (`starting`) et l'écho du
    /// premier message sont posés dans cette frame, avant toute réponse du harness ; le volet
    /// peut s'ouvrir aussitôt. La tâche rend l'id, ou `None` si le harness a refusé (la vue
    /// provisoire part alors, et son volet avec elle).
    pub fn begin_task(&mut self, task: NewTask, cx: &mut Context<Self>) -> (String, Task<Option<String>>) {
        self.begin_task_from(task, None, cx)
    }

    pub fn begin_task_from(&mut self, task: NewTask, draft: Option<DraftSlot>, cx: &mut Context<Self>) -> (String, Task<Option<String>>) {
        self.begin_task_identified(task, draft, fresh_task_id(), cx)
    }

    /// Génération de la connexion courante : une réponse d'une autre génération ne fait pas foi.
    pub(crate) fn connection_generation(&self) -> u64 {
        self.rt.generation
    }

    /// La lecture de statut et le client doivent toujours désigner le même abonnement.
    pub(crate) fn same_session_source(&self, client: &HarnessClient) -> bool {
        self.rt.subscription.as_ref().is_some_and(Subscription::is_open)
            && self.rt.connected_to.as_ref().is_some_and(|c| c.same(client))
            && self.rt.session_source.as_ref().is_some_and(|s| {
                self.connected_profile() == Some(s.data_dir.as_str())
                    && self.harness_launch.as_ref().and_then(|l| l.version.as_ref()) == Some(&s.version)
                    && s.transport.ptr_eq(&Arc::downgrade(client.transport()))
            })
    }

    pub(crate) fn can_measure_turns(&self, client: &HarnessClient, cx: &App) -> bool {
        self.harness_offers(TURN_CHANGES_METHOD) && client.is_real() && self.same_session_source(client)
            && self.connected_profile().is_some_and(crate::review::folder::local_folder_path)
            && cx.try_global::<inser_ui::core::CoreHandle>().is_some_and(|core| {
                crate::harness::core::launched_harness(&core.0).as_ref() == self.harness_launch.as_ref()
            })
    }

    pub(crate) fn local_trial_contract(&self) -> bool {
        !self.is_bash()
            && self.rpc_protocol == Some(4)
            && self.service_link.is_none()
            && self.harness_launch.as_ref().is_some_and(|l| l.kind == crate::harness::core::HarnessKind::Kernel)
            && self.rt.session_source.as_ref().is_some_and(|s| {
                self.connected_profile() == Some(s.data_dir.as_str())
                    && SessionSource::known_version(&s.version, self.harness_launch.as_ref())
            })
            && ["harness_start", "harness_folder_kind", "harness_sessions"].iter().all(|m| self.harness_announces(m))
    }

    /// Une délégation a déjà écrit cette identité. Ne jamais en substituer une autre.
    pub(super) fn begin_task_identified(
        &mut self, task: NewTask, draft: Option<DraftSlot>, task_id: String, cx: &mut Context<Self>,
    ) -> (String, Task<Option<String>>) {
        self.begin_checked_task(task, draft, task_id, None, cx)
    }

    pub(super) fn begin_checked_task(
        &mut self,
        task: NewTask,
        draft: Option<DraftSlot>,
        task_id: String,
        trial: Option<(crate::new_session::comparison::host::HostFuture<()>, Option<DraftSlot>)>,
        cx: &mut Context<Self>,
    ) -> (String, Task<Option<String>>) {
        self.begin_start(task, draft, task_id, trial, None, cx)
    }

    /// Même état pour le sélecteur et pour le contrôle après lecture du dossier.
    pub fn start_readiness(&self, engine: &crate::harness::EngineDescriptor, account: Option<&str>) -> crate::defaults::Readiness {
        let listed = self.meter_accounts.contains_key(&engine.id).then(|| self.session_accounts(&engine.id));
        crate::defaults::engine_readiness(engine, self.setup.get(&engine.id), account, &self.usage, listed.as_deref())
    }

    pub fn begin_draft_start(
        &mut self, task: NewTask, slot: DraftSlot, correction: Option<Confirmed>, cx: &mut Context<Self>,
    ) -> (String, Task<StartOutcome>) {
        self.begin_start(task, Some(slot), fresh_task_id(), None, correction.map(Box::new).map(StartWatch::Correction), cx)
    }

    pub(super) fn begin_managed_start(
        &mut self, task: NewTask, id: String, copy: Destination, cx: &mut Context<Self>,
    ) -> Task<StartOutcome> {
        self.begin_start(task, Some(copy.slot), id, None, Some(StartWatch::Copy(copy)), cx).1
    }

    fn begin_start<R: From<StartOutcome> + 'static>(
        &mut self,
        task: NewTask,
        draft: Option<DraftSlot>,
        task_id: String,
        trial: Option<(crate::new_session::comparison::host::HostFuture<()>, Option<DraftSlot>)>,
        watch: Option<StartWatch>,
        cx: &mut Context<Self>,
    ) -> (String, Task<R>) {
        let (correction, copy) = match watch {
            Some(StartWatch::Correction(c)) => (Some(*c), None),
            Some(StartWatch::Copy(destination)) => (None, Some(destination)),
            None => (None, None),
        };
        let slot = draft.or_else(|| trial.as_ref().and_then(|(_, slot)| *slot));
        if slot.is_some_and(|slot| self.has_managed_choice(slot)) != copy.is_some()
            || copy.as_ref().is_some_and(|c| {
                task.placement != Some(Placement::Worktree) || draft != Some(c.slot) || trial.is_some()
                    || !self.destination_current(c, &task_id, task.repo.as_deref().unwrap_or_default(), cx)
            })
        {
            Self::fail(cx, super::managed::changed());
            return (task_id, Task::ready(StartOutcome::Refused.into()));
        }
        // Un brouillon lié à une conversation importée ne part que dans elle, par tous les chemins.
        if slot.is_some_and(|slot| self.has_continuation(slot)) != task.continuation.is_some()
            || task.continuation.as_ref() != slot.and_then(|slot| self.continuation(slot))
        {
            let reason = super::native_import::draft_only();
            if let Some(error) = task.on_error { error(reason, cx); } else { Self::fail(cx, reason); }
            return (task_id, Task::ready(StartOutcome::Refused.into()));
        }
        // Seule la continuation confirmée peut prendre le brouillon marqué.
        // Après la réservation, le champ sera libre pour une autre intention.
        if let Some(slot) = draft {
            let drafts = crate::compose::drafts::DraftsStore::global(cx);
            if drafts.read(cx).correction_id(slot.key()) != correction.as_ref().map(Confirmed::id) {
                let reason = tr("Check the correction before starting.", "Vérifie la correction avant de démarrer.").to_owned();
                if let Some(error) = task.on_error { error(reason, cx); } else { Self::fail(cx, reason); }
                return (task_id, Task::ready(StartOutcome::Refused.into()));
            }
        }
        let comparing = trial.is_some();
        let trial_slot = trial.as_ref().and_then(|(_, slot)| *slot);
        if comparing && (task.placement != Some(Placement::Folder) || task.repo.is_none() || self.is_bash()) {
            let reason = tr("An isolated trial folder is required.", "Il faut une copie isolée pour cet essai.").to_string();
            if let Some(error) = task.on_error { error(reason, cx); } else { Self::fail(cx, reason); }
            return (task_id, Task::ready(StartOutcome::Refused.into()));
        }
        if let Some(reason) = self.read_only_service() {
            Self::fail(cx, reason.to_string());
            return (task_id, Task::ready(StartOutcome::Refused.into()));
        }
        let external = task.external || task.origin.is_some();
        let client = self.client_for(external.then_some(crate::harness::AuditActor::Mcp), cx);
        let bash = self.is_bash();
        let bash_no_project = self.bash_no_project;
        let bash_npm_registry = self.bash_npm_registry;
        let measure = task.repo.as_deref().is_some_and(|repo| !repo.is_empty()) && self.can_measure_turns(&client, cx);
        let text_only = self.text_only();
        let workers_on = !comparing && crate::defaults::TaskDefaultsStore::global(cx).read(cx).defaults.workers;
        let NewTask {
            repo: project,
            engine,
            placement: chosen,
            mode,
            consigne,
            goal,
            model,
            effort,
            instance,
            account,
            attachments,
            fast,
            announced,
            side_of,
            side_checkout,
            roots,
            continuation,
            on_error,
            origin,
            external,
        } = task;
        // Créée sur le bureau (aucun client MCP) : une personne répond aux cartes du premier tour.
        let attended = (!external && origin.is_none()).then_some(true);
        // Lue sur cette connexion : toute réponse d'une autre génération est écartée plus bas.
        let origin = self.origin_to_send(origin);
        // Bash tourne sur le login du CLI sans compte nommé : nommer celui que l'écran montre.
        let account = account.filter(|a| !a.is_empty())
            .or_else(|| if bash { self.account_on(&engine, None).map(|a| a.account.id.clone()) } else { None });
        let mode = mode.unwrap_or(PermissionMode::Auto);
        let fail = move |error: String, cx: &mut gpui_kit::App| match &on_error {
            Some(on_error) => on_error(error, cx),
            None => Self::fail(cx, error),
        };
        if side_checkout.as_ref().is_some_and(|copy| {
            bash || mode != PermissionMode::Plan || project.is_some() || chosen != Some(Placement::Folder)
                || side_of.as_ref() != Some(&copy.proof.task_id) || goal.is_some() || comparing || external || correction.is_some()
        }) {
            fail(crate::review::folder::unverified_checkout(), cx);
            return (task_id, Task::ready(StartOutcome::Refused.into()));
        }
        if let Some(link) = &continuation {
            let refusal = if comparing || external || side_of.is_some() || copy.is_some() || correction.is_some() || goal.is_some() || roots.is_some() {
                Some(super::native_import::draft_only())
            } else {
                self.continuation_refusal(link, &engine, project.as_deref())
            };
            if let Some(reason) = refusal {
                fail(reason, cx);
                return (task_id, Task::ready(StartOutcome::Refused.into()));
            }
        }
        // Chaque dossier garde ses droits : jamais un départ où l'hôte en ouvrirait un sans carte.
        if roots.is_some() {
            let refusal = if !self.rooted_starts {
                Some(super::roots::unavailable())
            } else if project.is_none() || comparing || external || side_of.is_some() || copy.is_some() || correction.is_some()
                || mode == PermissionMode::Full
            {
                Some(tr(
                    "Additional folders need an ordinary session in Auto or Plan. Nothing was sent.",
                    "Les dossiers supplémentaires demandent une session ordinaire en Auto ou en Plan. Rien n’a été envoyé.",
                ))
            } else if goal.is_some() {
                Some(tr("Start a goal in a session with one project.", "Lance l’objectif dans une session à un seul projet."))
            } else {
                None
            };
            if let Some(reason) = refusal {
                fail(reason.to_owned(), cx);
                return (task_id, Task::ready(StartOutcome::Refused.into()));
            }
        }
        if let Some(definition) = &goal {
            let refusal = if !self.goal_start_offered() {
                Some(Self::goal_start_unavailable())
            } else if mode == PermissionMode::Plan {
                Some(crate::thread::goals::goal_needs_execution())
            } else if !attachments.is_empty() || correction.is_some() || comparing {
                Some(tr(
                    "Start a goal separately from attachments, corrections or comparisons.",
                    "Lance l’objectif séparément des pièces jointes, corrections ou comparaisons.",
                ))
            } else {
                definition.refusal()
            };
            if let Some(reason) = refusal {
                fail(reason.to_owned(), cx);
                return (task_id, Task::ready(StartOutcome::Refused.into()));
            }
        }
        if !crate::harness::desktop_task(&task_id) || self.tasks.contains_key(&task_id)
            || self.logs.contains_key(&task_id) || self.rt.starting.contains(&task_id)
        {
            fail(tr("This session ID is unavailable.", "Cet identifiant de session est indisponible.").into(), cx);
            return (task_id, Task::ready(StartOutcome::Refused.into()));
        }
        // Sans projet : le dossier de session que le harness crée pour cette tâche, travaillé sur place.
        let mut placement = if project.is_none() { Placement::Folder } else { chosen.unwrap_or(Placement::Folder) };
        // Vue provisoire, dans cette frame : le `status` starting arrive avant la réponse de
        // `harness_start`. Sans projet, le dossier (encore inconnu) vient du harness juste après.
        let isolation = self.engines.iter().find(|e| e.id == engine).map(|e| e.isolation);
        self.tasks.insert(
            task_id.clone(),
            TaskView {
                task_id: task_id.clone(),
                repo: project.clone().unwrap_or_default(),
                engine: engine.clone(),
                account: account.clone(),
                instance: instance.clone().unwrap_or_else(|| engine.clone()),
                isolation,
                state: TaskState::Starting,
                error: None,
            },
        );
        self.logs.insert(task_id.clone(), TaskLog { loaded: true, ..Default::default() });
        self.meta.insert(
            task_id.clone(),
            TaskMeta {
                model: model.clone(),
                effort: effort.clone(),
                mode: Some(mode),
                placement: Some(placement),
                fast: fast.clone(),
                engine: Some(engine.clone()),
            },
        );
        if let Some(of) = &side_of {
            self.catalog = set_side(&self.catalog, &task_id, Some(of));
        }
        // Le premier message s'affiche tout de suite, comme dans une session existante.
        let names: Vec<&str> = attachments.iter().map(|a| a.name.as_str()).collect();
        let text = if consigne.trim().is_empty() { names.join(", ") } else { consigne.clone() };
        if !text.trim().is_empty() {
            self.echoes.insert(
                task_id.clone(),
                Echo { id: format!("start:{task_id}"), text, ts: crate::now_ms(), after_seq: i64::MIN, running_seen: false, switching: false },
            );
        }
        self.rt.starting.insert(task_id.clone());
        let files = attachments.iter().map(|a| {
            // Le compositeur encode ses pièces en base64 standard. Retrouver la taille
            // sans allouer une seconde copie décodée pour chaque démarrage.
            let size = a.content.split_once(";base64,").map_or(a.content.len(), |(_, data)| data.trim_end_matches('=').len() * 3 / 4);
            crate::compose::drafts::DraftFile { name: a.name.clone(), size: size as u64, content: a.content.clone() }
        }).collect();
        let sent = super::relay::SentMessage {
            id: format!("start:{task_id}"), text: consigne.clone(), files, mode: Some(mode), origin: origin.clone(),
            attended: attended.is_some(),
            initial_draft: draft.filter(|_| correction.is_none() && !comparing && side_of.is_none() && origin.is_none())
                .map(|slot| (slot, project.clone())),
            correction: correction.as_ref().map(|watch| watch.id().to_owned()),
        };
        self.rt.sent.insert(task_id.clone(), Rc::new(sent));
        if let Some(slot) = draft {
            self.rt.starting_drafts.insert(task_id.clone(), slot);
        }
        self.changed(cx);
        let generation = self.rt.generation;
        let epoch = self.epoch;
        let managed = copy.is_some();
        let guarded = correction.is_some() || managed;
        let starting_goal = goal.is_some();
        let id = task_id.clone();
        let owner = self.preview.live_key();
        let task = cx.spawn(async move |this, cx| {
            // La demande de démarrage elle-même est partie : seule sa réponse perdue rend la
            // session incertaine, pas celle d'un appel préalable (dossier, placement).
            let mut dispatched = false;
            let mut goal_proof = None;
            let mut copy_confirmed = false;
            let mut copy_refused = false;
            let started: Result<(TaskView, Option<u64>), String> = async {
                let validate = |placement: Placement, cx: &mut AsyncApp| {
                    this.update(cx, |s, _| {
                        if s.rt.generation != generation {
                            return Err(tr("The connection changed. Check the mode and try again.", "Connexion modifiée. Vérifie le mode et réessaie.").to_string());
                        }
                        if comparing && (s.read_only_service().is_some() || (client.is_real() && !s.local_trial_contract())) {
                            return Err(tr("The local Kernel is unavailable.", "Le Kernel local est indisponible.").to_string());
                        }
                        s.check_mode(Some(mode), &engine, instance.as_deref(), model.as_deref())?;
                        Ok(s.worker_start_issue(&engine, placement, Some(mode)).is_none())
                    }).map_err(|e| e.to_string())?
                };
                let workers_on = workers_on && roots.is_none() && continuation.is_none();
                let wants_workers = validate(placement, cx)? && workers_on && side_of.is_none() && !bash;
                if bash && ((text_only && !attachments.is_empty()) || (attachments.is_empty() && consigne.trim().is_empty())) {
                    return Err(tr(
                        "Bash needs a text message without attachments.",
                        "Bash demande un message texte sans pièce jointe.",
                    )
                    .into());
                }
                if bash && !bash_no_project && project.as_deref().is_none_or(|p| p.trim().is_empty()) {
                    return Err(tr(
                        "This version of Bash needs a project folder.",
                        "Cette version de Bash demande un dossier de projet.",
                    )
                    .into());
                }
                let repo = match &project {
                    // Bash crée lui-même le dossier de la session, en la démarrant.
                    None if bash => String::new(),
                    None => {
                        let folder = client.session_folder(TaskCall::new(&task_id)).await?;
                        let _ = this.update(cx, |s, cx| {
                            if s.rt.generation == generation && let Some(view) = s.tasks.get_mut(&task_id) {
                                view.repo = folder.clone();
                                s.changed(cx);
                            }
                        });
                        folder
                    }
                    Some(p) => p.clone(),
                };
                // Le placement que le harness acceptera pour ce dossier. Travailler sur place se
                // demande et s'obtient ; une copie du Kernel, seulement s'il la propose encore.
                // Bash annonce toujours folder : son démarrage dit lui-même ce qu'il refuse.
                // Le Kernel accepte une copie Git déjà créée comme dossier. Pour cette seule
                // admission, ne pas demander au Kernel une seconde copie sur une branche mobile.
                if let Some((verify, _)) = trial {
                    verify.await?;
                } else if !bash && let Some(project) = &project {
                    let found = client.folder_kind(project.clone()).await?;
                    if wants_workers && let Some(issue) = crate::new_session::worker_worktree_issue(&found) {
                        return Err(issue.to_owned());
                    }
                    // L'écran « nouvelle session » a déjà compté ; le Board et les demandes externes, non.
                    if announced.is_none() && side_of.is_none() && placement == Placement::Folder
                        && cx.update(|cx| crate::new_session::oversized(&found, project, cx)).await
                    {
                        placement = Placement::Worktree;
                        let _ = this.update(cx, |s, cx| {
                            if s.rt.generation != generation { return; }
                            s.meta.entry(task_id.clone()).or_default().placement = Some(placement);
                            s.changed(cx);
                        });
                    }
                    let found = crate::new_session::planned(found, placement);
                    // L'écran « nouvelle session » a annoncé un placement : la session ne démarre que là.
                    if let Some(shown) = &announced
                        && let Some(refused) = crate::new_session::placement_holds(shown.as_ref(), &found)
                    {
                        return Err(tr_format!("Session did not start: {refused}", "Session non démarrée : {refused}"));
                    }
                    if found.kind != placement {
                        placement = found.kind;
                        let _ = this.update(cx, |s, cx| {
                            if s.rt.generation != generation { return; }
                            s.meta.entry(task_id.clone()).or_default().placement = Some(found.kind);
                            s.changed(cx);
                        });
                    }
                }
                // Travailleurs (AC-3.1) : en worktree seulement, jamais pour un chat latéral.
                let supported = validate(placement, cx)?;
                let workers = (workers_on && side_of.is_none() && supported).then_some(true);
                let start = StartCall {
                    consigne: consigne.clone(),
                    attachments: attachments.clone(),
                    model: model.clone(),
                    effort: effort.clone(),
                    fast: fast.clone().filter(|f| !f.is_empty()),
                    task_id: task_id.clone(),
                    repo: repo.clone(),
                    engine: engine.clone(),
                    account: account.clone().filter(|a| !a.is_empty()),
                    instance: instance.clone().filter(|i| !i.is_empty()),
                    placement,
                    permission_mode: mode,
                    workers,
                    system: None,
                    system_digest: None,
                    origin: origin.clone(),
                    attended,
                };
                if let Some(copy) = &copy {
                    // L’autorisation ne couvre jamais un envoi sur place, même en cas de perte du lien.
                    let pending = |s: &Self, cx: &mut gpui_kit::App| {
                        s.destination_current(copy, &task_id, &repo, cx) && client.same(&Self::client(cx))
                            && s.rt.starting_drafts.get(&task_id) == Some(&copy.slot) && s.tasks.contains_key(&task_id)
                            && !s.deleting.contains(&task_id)
                    };
                    let first = this.update(cx, |s, cx| {
                        (pending(s, cx) && !s.rt.stop_after_start.contains(&task_id))
                            .then(|| client.start_managed(start, &copy.guard, bash_npm_registry, measure))
                    }).ok().flatten().ok_or_else(super::managed::changed)?;
                    dispatched = true;
                    let error = match first.await {
                        Ok(started) => return Ok(started),
                        Err(error) => error,
                    };
                    let code = error.strip_prefix("Managed worktree: ");
                    if let Some(read) = this.update(cx, |s, cx| {
                        pending(s, cx).then(|| client.managed_admission(task_id.clone()))
                    }).ok().flatten() {
                        match read.await {
                            Ok(ManagedAdmission::Started) => copy_confirmed = true,
                            Ok(ManagedAdmission::Absent) => copy_refused = code.is_some_and(|c| c.bytes().all(|b| b.is_ascii_alphabetic()))
                                || start_refused(&error),
                            _ => {}
                        }
                    }
                    return Err(match code {
                        Some(code) => copy_reason(code.split_whitespace().next().unwrap_or_default()).to_string(),
                        None => crate::harness::managed::explain_start(error),
                    });
                }
                if let Some(goal) = goal {
                    // Ni consigne ordinaire, ni second appel pour poser les limites. Une réponse
                    // perdue n'est redemandée qu'une fois, sur le même lien et sous la même clé.
                    let request = GoalStartCall {
                        start: StartCall { consigne: String::new(), ..start },
                        goal,
                        idempotency_key: format!("goal-start:{task_id}"),
                    };
                    let pending = |s: &Self, cx: &mut gpui_kit::App| {
                        s.rt.generation == generation && client.same(&Self::client(cx)) && s.goal_start_offered()
                            && s.rt.starting.contains(&task_id) && s.tasks.contains_key(&task_id) && !s.deleting.contains(&task_id)
                            && !s.goal_start_in_thread(&task_id)
                    };
                    let send = |cx: &mut AsyncApp| this.update(cx, |s, cx| {
                        (pending(s, cx) && !s.rt.stop_after_start.contains(&task_id)).then(|| client.start_goal(&request))
                    }).ok().flatten();
                    let first = send(cx).ok_or_else(|| Self::goal_start_unavailable().to_string())?;
                    dispatched = true;
                    let mut result = first.await;
                    if result.as_ref().is_err_and(|e| crate::thread::mission::lost_answer(e))
                        && let Some(same) = send(cx)
                    {
                        result = same.await;
                    }
                    // Ni réponse ni message du journal : lire la clé, sans redemander de
                    // démarrage. Une lecture impossible conserve l'incertitude d'origine.
                    if result.as_ref().is_err_and(|e| crate::thread::mission::lost_answer(e))
                        && let Some(read) = this.update(cx, |s, cx| {
                            pending(s, cx).then(|| client.goal_start_proof(&request))
                        }).ok().flatten()
                    {
                        goal_proof = read.await.ok().flatten();
                    }
                    return result.map(|view| (view, None));
                }
                if mode == PermissionMode::Plan && let Some(main) = &side_of {
                    if placement != Placement::Folder {
                        return Err(crate::review::folder::unverified_folder());
                    }
                    if let Some(copy) = &side_checkout
                        && !cx.update(|cx| copy.session_current(cx))
                    {
                        return Err(crate::review::folder::unverified_checkout());
                    }
                    let valid = this.update(cx, |s, cx| {
                        s.epoch == epoch && s.rt.generation == generation && client.same(&Self::client(cx))
                            && s.session_connected(main) && !s.deleting.contains(main) && s.released_copy(main).is_none()
                            && s.rt.starting.contains(&task_id) && !s.deleting.contains(&task_id)
                            && s.tasks.get(main).is_some_and(|owner| owner.engine == engine
                                && side_checkout.as_ref().is_none_or(|copy| copy.proof.origin == owner.repo))
                    }).unwrap_or(false);
                    if !valid {
                        return Err(crate::review::folder::unverified_folder());
                    }
                    if let Some(copy) = &side_checkout {
                        dispatched = true;
                        return client.start_reader(start, (&copy.proof).into()).await.map(|view| (view, None));
                    }
                }
                if let Some(roots) = roots {
                    let asked = roots.extra_directories();
                    cx.background_spawn(async move { roots.check() }).await?;
                    // Aucune attente entre ce contrôle et l'appel : l'annonce vaut pour ce client.
                    let first = this.update(cx, |s, cx| {
                        (s.rooted_starts && s.rt.generation == generation && client.same(&Self::client(cx))
                            && s.rt.starting.contains(&task_id) && s.tasks.contains_key(&task_id) && !s.deleting.contains(&task_id))
                            .then(|| {
                                let call = crate::harness::RootedStart {
                                    start, extra_directories: asked.clone(), root_attribution: crate::harness::ROOT_ATTRIBUTION_PROTOCOL,
                                };
                                if bash {
                                    client.bash_start_rooted(call, bash_npm_registry, measure)
                                } else {
                                    client.start_rooted(&call).map(|r| r.map(|task| (task, None))).boxed()
                                }
                            })
                    }).ok().flatten().ok_or_else(|| super::roots::unavailable().to_string())?;
                    dispatched = true;
                    let (started, revision) = first.await?;
                    let kept = started.keeps(&asked);
                    let _ = this.update(cx, |s, cx| {
                        if s.rt.generation == generation { s.rooted_started(&task_id, started.roots, kept, cx); }
                    });
                    return Ok((started.view, revision));
                }
                if let Some(link) = &continuation {
                    let mut request = Some(start);
                    let mut prepared = None;
                    // Une réponse perdue se redemande une fois, sur ce lien et sous la même clé :
                    // l'hôte rend la même session, sans second tour.
                    let mut send = |cx: &mut AsyncApp| this.update(cx, |s, cx| {
                        let current = s.rt.generation == generation && client.same(&Self::client(cx))
                            && s.continuation_refusal(link, &engine, Some(&repo)).is_none()
                            && s.rt.starting.contains(&task_id) && s.tasks.contains_key(&task_id) && !s.deleting.contains(&task_id);
                        current.then(|| {
                            let start = prepared.get_or_insert_with(|| {
                                s.import_start(request.take().expect("premier envoi"), link, bash_npm_registry, measure)
                            });
                            client.start_importing(start)
                        })
                    }).ok().flatten();
                    let first = send(cx).ok_or_else(|| crate::persist::imports::NativeRefusal::NoHostContract.label().to_string())?;
                    dispatched = true;
                    let mut answer = first.await;
                    if answer.as_ref().is_err_and(|e| crate::thread::mission::lost_answer(e))
                        && let Some(same) = send(cx)
                    {
                        answer = same.await;
                    }
                    return match answer? {
                        ImportStarted::Session(view, revision) => Ok((view, revision)),
                        ImportStarted::Refused(refused) => {
                            Err(this.update(cx, |s, _| s.import_refused(&refused)).unwrap_or_else(|_| refused.code.label().into()))
                        }
                    };
                }
                let launch = |start| {
                    if bash { client.bash_start(start, bash_npm_registry, measure) } else { client.start(start).map(|r| r.map(|view| (view, None))).boxed() }
                };
                if guarded || trial_slot.is_some() {
                    // Aucune attente ni notification entre le verdict et l’appel du client.
                    let answer = this.update(cx, |s, cx| {
                        if !client.same(&Self::client(cx)) || !s.rt.starting.contains(&task_id)
                            || !s.tasks.contains_key(&task_id) || s.deleting.contains(&task_id)
                        {
                            return Err(tr("The session changed. Check again.", "La session a changé. Vérifie de nouveau.").into());
                        }
                        if let Some(watch) = correction {
                            watch.before_start(&start, s, cx)?;
                        } else if let Some(reason) = trial_slot.and_then(|slot| s.draft_comparison_refusal(slot, cx)) {
                            return Err(reason.into());
                        }
                        dispatched = true;
                        Ok::<_, String>(launch(start))
                    }).map_err(|e| e.to_string())??;
                    answer.await
                } else {
                    dispatched = true;
                    launch(start).await
                }
            }
            .await;
            let bash_revision = started.as_ref().ok().and_then(|(_, revision)| *revision);
            let started = started.and_then(|(view, _)| {
                if view.task_id == task_id && (!guarded || (view.engine == engine && Some(&view.repo) == project.as_ref())) {
                    Ok(view)
                } else {
                    Err(tr(
                        "The harness did not respond to the expected session ID.",
                        "Le harness n'a pas répondu à l’identifiant de session attendu.",
                    ).into())
                }
            });
            // Le flux peut avoir livré le travail avant une erreur contradictoire.
            // La ligne provisoire et son écho seuls ne sont jamais une preuve.
            let confirmed_goal = starting_goal && dispatched && started.as_ref().is_err_and(|e| crate::thread::mission::lost_answer(e))
                && this.update(cx, |s, cx| {
                    s.rt.generation == generation && client.same(&Self::client(cx)) && s.rt.starting.contains(&task_id)
                        && s.tasks.contains_key(&task_id) && !s.deleting.contains(&task_id)
                        && (goal_proof.is_some() || s.goal_start_in_thread(&task_id))
                }).unwrap_or(false);
            let observed = confirmed_goal || copy_confirmed || (guarded && dispatched && started.is_err() && this.update(cx, |s, _| {
                s.logs.get(&task_id).is_some_and(|l| !l.entries.is_empty())
                    || (s.rt.generation == generation && s.tasks.get(&task_id).is_some_and(|t| t.state != TaskState::Starting))
            }).unwrap_or(true));
            let uncertain = dispatched && started.as_ref().is_err_and(|e| {
                if managed { observed || !copy_refused } else if guarded { observed || !start_refused(e) } else { crate::thread::mission::lost_answer(e) }
            });
            let outcome = match &started {
                Ok(_) => StartOutcome::Admitted { task: task_id.clone(), current: false },
                Err(_) if copy_confirmed => StartOutcome::Admitted { task: task_id.clone(), current: false },
                Err(_) if uncertain => StartOutcome::Uncertain { task: task_id.clone() },
                Err(_) => StartOutcome::Refused,
            };
            if let Ok(view) = &started {
                let Ok(saved) = this.update(cx, |s, cx| s.preview.confirm_start(owner, &view.repo, generation, s.rt.generation, cx))
                    else { return outcome.into() };
                saved.await;
            }
            // Une réponse ancienne ne remplace jamais les vues relues. Ses réservations
            // ne survivent pas. Sinon une session relue du harness différerait Stop pour toujours
            // et le volet de brouillon resterait indisponible.
            let current = this.update(cx, |s, cx| {
                if s.rt.generation == generation {
                    return true;
                }
                if guarded && !uncertain && started.is_err() && s.epoch == epoch {
                    // Une perte de lien peut avoir laissé la ligne provisoire en échec.
                    s.remove_start(&task_id, draft, guarded, cx);
                    return false;
                }
                s.rt.starting.remove(&task_id);
                if let Some(slot) = s.rt.starting_drafts.remove(&task_id)
                    && !s.tasks.contains_key(&task_id)
                {
                    // Vues oubliées (déconnexion) : le brouillon reprend la place du volet.
                    s.restore_draft(&task_id, slot);
                }
                // Un Stop demandé sur la session relue entre-temps part maintenant.
                s.release_stop(&task_id, cx);
                s.changed(cx);
                false
            });
            let current = matches!(current, Ok(true));
            let receipt = match started {
                Ok(_) if !current => outcome,
                Err(_) if !current && !guarded => outcome,
                Ok(view) => {
                    // L'état le plus récent est celui des updates reçues entre-temps.
                    if this.update(cx, |s, cx| {
                        s.rt.starting.remove(&task_id);
                        s.rt.starting_drafts.remove(&task_id);
                        let view = match s.tasks.get(&task_id) {
                            Some(seen) => TaskView { state: seen.state, error: seen.error.clone(), ..view },
                            None => view,
                        };
                        s.tasks.insert(task_id.clone(), view);
                        if let Some(revision) = bash_revision {
                            s.declare_conversation_revision(&task_id, revision);
                        }
                        s.continued(draft, cx);
                        s.changed(cx);
                        if bash {
                            s.load_changes(&task_id, cx).detach();
                        }
                        // Arrêté pendant le démarrage : l'arrêt part dès que le message est au transcript.
                        s.release_stop(&task_id, cx);
                    }).is_err() {
                        return outcome.into();
                    }
                    // US20 · Actions « à la création » de la copie neuve du Kernel, jamais sous
                    // Bash ni pour un chat latéral. Le store des actions relit celui des sessions
                    // hors de la mise à jour. Une issue ou un refus ne touche jamais la session.
                    if !bash && placement == Placement::Worktree && side_of.is_none() {
                        cx.update(|cx| {
                            crate::review::terminals::project_actions::ProjectActions::on_session_created(&task_id, generation, cx)
                        });
                    }
                    StartOutcome::Admitted { task: task_id, current: true }
                }
                Err(e) => {
                    if current {
                        let _ = this.update(cx, |s, cx| {
                            if observed {
                                s.rt.starting.remove(&task_id);
                                s.rt.starting_drafts.remove(&task_id);
                                // Le premier tour existe au journal même si le flux n'a pas
                                // livré son message. Sa relecture remplacera l'écho et libérera Échap.
                                if copy_confirmed || (goal_proof == Some(GoalStartProof::TurnStarted) && !s.goal_start_in_thread(&task_id)) {
                                    s.load_transcript(&task_id, true, cx).detach();
                                }
                                s.release_stop(&task_id, cx);
                                s.changed(cx);
                            } else {
                                s.remove_start(&task_id, draft, guarded, cx);
                            }
                        });
                    }
                    // L'objectif est admis. Ne pas restaurer un brouillon qui pourrait le
                    // doubler, ni déduire le chemin de la copie d'une vue provisoire.
                    if (confirmed_goal || copy_confirmed) && current {
                        return StartOutcome::Admitted { task: task_id, current: true }.into();
                    }
                    if copy_confirmed { return outcome.into(); }
                    // Réponse perdue : le harness a peut-être démarré la session. Le brouillon
                    // revient, mais un nouvel essai pourrait la doubler : le dire.
                    let e = if managed && uncertain {
                        tr_format!(
                            "Copy start unconfirmed ({e}). Check the session list and any copy left in place before trying again.",
                            "Démarrage en copie non confirmé ({e}). Vérifie les sessions et les copies conservées avant de réessayer."
                        )
                    } else if guarded && uncertain {
                        tr_format!(
                            "Start unconfirmed ({e}). Check the thread from the original session card. Nothing will be resent.",
                            "Démarrage non confirmé ({e}). Vérifie le fil depuis la fiche de la session d’origine. Rien ne sera renvoyé."
                        )
                    } else if uncertain {
                        tr_format!(
                            "No answer while starting the session ({e}). It may have started anyway: check the session list after reconnecting before sending again.",
                            "Pas de réponse au démarrage de la session ({e}). Elle a peut-être démarré : vérifie la liste des sessions après reconnexion avant de renvoyer."
                        )
                    } else {
                        e
                    };
                    cx.update(|cx| fail(e, cx));
                    outcome
                }
            };
            receipt.into()
        });
        (id, task)
    }

    fn remove_start(&mut self, id: &str, draft: Option<DraftSlot>, guarded: bool, cx: &mut Context<Self>) {
        self.rt.starting.remove(id);
        self.rt.starting_drafts.remove(id);
        self.rt.stop_after_start.remove(id);
        self.rt.user_stops.remove(id);
        if guarded {
            self.rt.sent.remove(id);
        }
        self.tasks.shift_remove(id);
        self.logs.remove(id);
        self.meta.remove(id);
        self.echoes.remove(id);
        self.mode_choice.remove(id);
        self.catalog = forget(&self.catalog, id);
        if let Some(slot) = draft {
            self.restore_draft(id, slot);
        } else {
            self.drop_pane(id);
        }
        self.changed(cx);
    }

    /// Nouveau tour ; une tâche fermée ou en échec est rouverte. `choice` : modèle et effort de
    /// ce message (retenus ensuite), sinon ceux retenus pour la tâche.
    pub fn send(
        &mut self,
        task_id: &str,
        consigne: String,
        mode: Option<PermissionMode>,
        choice: Option<TurnChoice>,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        if !self.tasks.contains_key(task_id) {
            return Task::ready(false);
        }
        let turn = self.send_turn(task_id, consigne, Vec::new(), mode, choice, None, None, None, None, cx);
        cx.spawn(async move |_, cx| match turn.await {
            Ok(()) => true,
            Err(e) => {
                cx.update(|cx| Self::fail(cx, e));
                false
            }
        })
    }

    /// Le mode choisi part avec le message suivant. Seul Kernel approuve les demandes
    /// levées par ce choix (`lifted_by`). Bash garde chaque décision explicite et le tour
    /// continue dans le mode envoyé. Revenir à ce mode efface le choix.
    pub fn choose_mode(&mut self, task_id: &str, mode: PermissionMode, cx: &mut Context<Self>) {
        if let Some(reason) = self.read_only_service() {
            Self::fail(cx, reason);
            return;
        }
        if let Err(reason) = self.check_turn_mode(task_id, Some(mode), Some(&self.task_choice(task_id)), self.shown_engine(task_id).as_deref()) {
            Self::fail(cx, reason);
            return;
        }
        let sent = self.meta.get(task_id).and_then(|m| m.mode);
        if sent == Some(mode) {
            self.mode_choice.remove(task_id);
        } else {
            self.mode_choice.insert(task_id.to_string(), mode);
        }
        self.answer_lifted(task_id, cx);
        self.changed(cx);
    }

    /// Approuve (cette carte seulement) les demandes de `task_id` que son mode choisi lève. La
    /// carte reste affichée jusqu'à sa fermeture par le harness ; un refus de la réponse la laisse
    /// là, avec une notification.
    pub(crate) fn answer_lifted(&mut self, task_id: &str, cx: &mut Context<Self>) {
        // L'accord réseau de Bash vaut pour une seule connexion, même après un changement de mode.
        if self.is_bash() || self.read_only_service().is_some() {
            return;
        }
        let Some(mode) = self.mode_choice.get(task_id).copied() else { return };
        if self.check_turn_mode(task_id, Some(mode), Some(&self.task_choice(task_id)), self.shown_engine(task_id).as_deref()).is_err() {
            return;
        }
        let lifted: Vec<String> = self
            .cards
            .values()
            .filter(|c| c.task_id == task_id && !self.rt.answering.contains(&c.id) && crate::thread::approval::lifted_by(mode, c))
            .map(|c| c.id.clone())
            .collect();
        for card_id in lifted {
            self.approve_by_mode(&card_id, cx).detach();
        }
    }

    /// Sous Kernel, `harness_interrupt` arrête la cellule et le tour continue.
    /// Bash traite cet appel comme un arrêt du tour entier.
    pub fn interrupt(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        let call = Self::client(cx).interrupt(TaskCall::new(task_id));
        Self::report(call, cx)
    }

    /// Le Stop de l'utilisateur (`harness_stop`) : le tour en cours finit, la session reste
    /// ouverte, la file se suspend. Un harness qui ne connaît pas la méthode : `harness_interrupt`.
    pub fn stop(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        self.stop_turn(task_id, true, cx)
    }

    pub(crate) fn stop_turn(&mut self, task_id: &str, hold: bool, cx: &mut Context<Self>) -> Task<()> {
        let stop = self.stop_with_ack(task_id, hold, cx);
        cx.spawn(async move |_, _| { stop.await; })
    }

    /// L'accord MCP vise un tour précis. Aucun état de Stop manuel, aucune
    /// suspension de file : le tour suivant peut déjà travailler à la réponse.
    pub(super) fn stop_observed(
        &self,
        task_id: &str,
        target: inser_core::control_mcp::ObservedTurn,
        cx: &mut Context<Self>,
    ) -> Task<StopAck> {
        if !self.targeted_stop_offered() {
            return Task::ready(StopAck::Unsupported);
        }
        if target.generation != self.rt.generation || target.created_seq <= 0 || target.created_ms <= 0
            || target.started_seq <= target.created_seq || target.turn == 0
            || crate::settings::mcp::control::observed_turn(self, task_id, cx) != Some(target)
            || self.echoes.contains_key(task_id) || self.rt.starting.contains(task_id)
            || self.rt.stop_calls.contains_key(task_id) || self.following_stop(task_id).is_some()
            || self.queues.get(task_id).is_some_and(|q| q.stop_on_admission.is_some())
        {
            return Task::ready(StopAck::TurnChanged);
        }
        let Some(client) = crate::harness::current_harness_client(cx) else { return Task::ready(StopAck::TurnChanged) };
        if self.rt.connected_to.as_ref().is_none_or(|linked| !linked.same(&client))
            || (client.is_real() && !self.same_session_source(&client))
        {
            return Task::ready(StopAck::TurnChanged);
        }
        let stop = client.stop_observed(inser_core::harness::ssh::StopTurn {
            task_id: task_id.to_string(),
            expected_created: target.created_seq,
            expected_created_ms: target.created_ms,
            expected_turn: target.turn,
            expected_started_seq: target.started_seq,
        });
        cx.spawn(async move |_, _| {
            match stop.await {
                Ok(true) => StopAck::Confirmed,
                Ok(false) => StopAck::TurnChanged,
                Err(e) if unknown_method(&e, "harness_stop_turn")
                    || e == "targeted stop requires Kernel isolation and an in-place task or a keyed first turn without workers" => StopAck::Unsupported,
                Err(_) => StopAck::Unconfirmed,
            }
        })
    }

    fn stop_with_ack(&mut self, task_id: &str, hold: bool, cx: &mut Context<Self>) -> Task<StopAck> {
        if hold {
            if let Some(next) = self.following_stop(task_id) {
                self.wait_for_admission(task_id, next.to_string(), cx);
                return Task::ready(StopAck::Unconfirmed);
            }
            if self.queues.get(task_id).is_some_and(|q| q.stop_on_admission.is_some()) {
                return Task::ready(StopAck::Unconfirmed);
            }
        }
        let deferred = self.stop_must_wait(task_id);
        if hold {
            if deferred || self.turn_active(task_id) {
                self.rt.user_stops.insert(task_id.to_owned());
            }
            self.hold_queue(task_id, cx);
        }
        // Le message qui vient de partir n'est pas encore au transcript (`harness_start` en vol, ou
        // tour pas encore commencé) : l'arrêt attend qu'il y soit. Le message reste ainsi dans le fil,
        // vrai, suivi de « Tour arrêté », comme dans Claude Code (`release_stop`).
        if deferred {
            self.rt.stop_after_start.insert(task_id.to_string());
            return Task::ready(StopAck::Unconfirmed);
        }
        if let Some(pending) = self.rt.stop_calls.get(task_id).cloned() {
            return cx.spawn(async move |_, _| pending.await);
        }
        let client = Self::client(cx);
        let generation = self.rt.generation;
        let id = task_id.to_string();
        let stop = client.stop(TaskCall::new(&id));
        let pending = cx.spawn(async move |this, cx| {
            let result = match stop.await {
                // Un harness d'avant `harness_stop` : l'interruption, si ce tour est encore là.
                Err(e) if unknown_method(&e, "harness_stop") => {
                    let active = this.update(cx, |s, _| s.rt.generation == generation && s.turn_active(&id));
                    if matches!(active, Ok(true)) { client.interrupt(TaskCall::new(&id)).await } else { Ok(false) }
                }
                result => result,
            };
            let ack = match &result {
                Ok(true) => StopAck::Confirmed,
                Ok(false) => StopAck::TurnChanged,
                Err(e) if unknown_method(e, "harness_stop") => StopAck::Unsupported,
                Err(_) => StopAck::Unconfirmed,
            };
            this.update(cx, |s, cx| {
                if s.rt.generation != generation {
                    return StopAck::Unconfirmed;
                }
                s.rt.stop_calls.remove(&id);
                if let Err(e) = result {
                    s.rt.user_stops.remove(&id);
                    s.hold_failed_stop(&id, cx);
                    Self::fail(cx, e);
                } else if s.queues.contains_key(&id) {
                    s.pump(&id, false, cx).detach();
                }
                ack
            }).unwrap_or(StopAck::Unconfirmed)
        }).shared();
        self.rt.stop_calls.insert(task_id.to_owned(), pending.clone());
        cx.spawn(async move |_, _| pending.await)
    }

    /// `harness_close` : arrête moteur et noyau, garde le worktree.
    pub fn close(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        let call = Self::client(cx).close(TaskCall::new(task_id));
        Self::report(call, cx)
    }

    /// Attend un appel ; un refus est notifié.
    fn report<T: 'static>(call: HarnessFuture<T>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |_, cx| {
            if let Err(e) = call.await {
                cx.update(|cx| Self::fail(cx, e));
            }
        })
    }
}

#[cfg(test)]
mod trial_profile_tests {
    use super::SessionSource;
    use crate::harness::core::{HarnessKind, Launched};

    #[test]
    fn us30_le_numero_seul_exige_le_kernel_local_de_meme_version() {
        let local = |v: &str| Launched { kind: HarnessKind::Kernel, version: Some(v.into()), bash: false, notice: None };
        for v in ["0.6.1", "0.6.8"] {
            assert!(SessionSource::known_version(v, Some(&local(v))));
            assert!(!SessionSource::known_version(v, None));
            let bash = Launched { kind: HarnessKind::Bash, ..local(v) };
            assert!(!SessionSource::known_version(v, Some(&bash)));
            assert!(!SessionSource::known_version(v, Some(&local("0.6.0"))));
        }
        for v in ["0.6.", ".6.8", "0.6.8.9", "legacy", "unknown 0.6.8", "0.6.8 beta"] {
            assert!(!SessionSource::known_version(v, Some(&local(v))));
        }
        assert!(SessionSource::known_version("orcharness-kernel 0.6.1", None));
        assert!(SessionSource::known_version("orcharness-bash 0.5.2", None));
        assert!(!SessionSource::known_version("orcharness-bash 0.5.2", Some(&local("0.6.8"))));
    }
}
