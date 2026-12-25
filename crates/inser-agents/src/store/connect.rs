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
            for task in past {
                s.tasks.entry(task.task_id.clone()).or_insert(task);
            }
            if bash {
                s.rt.harness_titles.extend(titles);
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
            s.apply_screen(screen);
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
                    if let Ok(status) = &status {
                        s.rpc_protocol = status.rpc_protocol;
                        s.session_protocols = SessionProtocols::from_status(status);
                        s.note_message_origin(false);
                        s.learn_steering_profile(Some(status));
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
        self.rt.promoting = false;
        self.rt.verifying.clear();
        if self.service_link.is_some() {
            self.mode_choice.clear();
        }
        self.rt.pending_reads.clear();
        self.rt.loading_transcripts.clear();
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
        self.models.clear();
        self.model_errors.clear();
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
        self.flags = FlagsSlot::default();
        self.fallbacks = FallbacksSlot::default();
        self.secrets = SecretsSlot::default();
        self.schedules = SchedulesSlot::default();
        self.usage_history = UsageHistory::default();
    }

    /// Les données venues du harness, vidées.
    fn empty_data(&mut self) {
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
        self.forget_compaction_link();
        self.turn_edits_lost();
        self.goal_protocol = None;
        self.workers_protocol = None;
        self.rt.legacy_workers = false;
        self.plan_control_protocol = None;
        self.card_payload_protocol = None;
        self.card_write_diff_protocol = None;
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
        self.forget_compaction_link();
        self.turn_edits_lost();
        self.goal_protocol = None;
        self.workers_protocol = None;
        self.rt.legacy_workers = false;
        self.plan_control_protocol = None;
        self.card_payload_protocol = None;
        self.card_write_diff_protocol = None;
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
        self.preview.invalidate(cx);
        #[cfg(target_os = "macos")]
        self.save_projection();
        self.connected = false;
        self.rt.generation += 1;
        self.rt.connecting = None;
        self.rt.pending_reads.clear();
        self.rt.loading_transcripts.clear();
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
        self.rt.session_source = None;
        self.close_for_restart(cx);
        let apply = crate::harness::core::apply_harness_update(&inser_ui::core::CoreHandle::get(cx));
        cx.spawn(async move |_, _| apply.await)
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
        let install = crate::harness::core::install_harness_package(&core, source);
        let store = Self::global(cx);
        cx.spawn(async move |cx| {
            let installed = install.await?;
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
        self.rt.transcript_resets.clear();
        self.rt.transcript_revisions.clear();
        self.rt.harness_titles.clear();
        self.rt.adopting.clear();
        self.rt.seen_states.clear();
        self.rt.loading_models.clear();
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
        self.empty_data();
        self.changed(cx);
    }

    /// Un travailleur lancé depuis l'ouverture de la fenêtre : sa vue vient de son
    /// `task.created`, son état de la dernière nouvelle reçue.
    fn adopt_worker(&mut self, id: String, cx: &mut Context<Self>) {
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
                let Some(parent) = s.coordinator_in(&id) else { return };
                if s.tasks.contains_key(&id) {
                    return;
                }
                let Some(mut view) = journal_tasks(&events).into_iter().find(|t| t.task_id == id) else { return };
                if s.rpc_protocol.is_some_and(|p| p <= 2) || s.rt.legacy_workers {
                    legacy_engine(&mut view);
                }
                if view.engine.is_empty() && s.workers_offered() {
                    s.read_worker_engines(parent, cx);
                }
                let seen = s.rt.seen_states.remove(&id);
                let placement = past_placements(&events).get(&id).copied().unwrap_or(Placement::Worktree);
                let (state, error) = seen.unwrap_or((TaskState::Running, None));
                s.tasks.insert(id.clone(), TaskView { state, error, ..view });
                s.meta.entry(id.clone()).or_default().placement = Some(placement);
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
                self.questions.insert(question.id.clone(), question.clone());
                if is_archived(&self.catalog, &question.task_id) {
                    self.catalog = crate::catalog::set_archived(&self.catalog, &question.task_id, None);
                }
            }
            Update::QuestionClosed { task_id, question_id } => self.close_question(task_id, question_id),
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
                    self.rt.transcript_resets.insert(task_id.clone(), *seq);
                    self.logs.entry(task_id.clone()).or_default().loaded = false;
                    self.load_transcript(task_id, true, cx).detach();
                    if self.changes.contains_key(task_id) {
                        self.load_changes(task_id, cx).detach();
                    }
                }
            }
            Update::Status { task_id, state: TaskState::Failed | TaskState::Closed | TaskState::Idle, .. } => {
                if !self.rt.stop_after_start.contains(task_id) {
                    self.rt.user_stops.remove(task_id);
                }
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
            // Un tour qui commence ou finit prend ou rend une place : l'occupation affichée suit.
            if before != Some(state) && self.places.view.is_some() {
                self.load_places(true, cx).detach();
            }
            // Fin de tour : des changements déjà chargés sont rechargés.
            if state == TaskState::Idle && before != Some(TaskState::Idle) && self.changes.contains_key(task_id) {
                self.load_changes(task_id, cx).detach();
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
                return Task::ready(());
            }
        }
        self.rt.next_transcript_read += 1;
        let request = self.rt.next_transcript_read;
        let key = task_id.to_string();
        let generation = self.rt.generation;
        let client = Self::client(cx);
        let read = if self.is_bash() { client.bash_transcript(task_id) } else { client.transcript(TaskCall::new(task_id)) };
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
                    Ok(entries) => {
                        let log = s.logs.entry(task_id.clone()).or_default();
                        // Une annulation ou un rétablissement retire des entrées. Une simple
                        // union les ressusciterait. Les entrées reçues depuis restent visibles.
                        if let Some(seq) = s.rt.transcript_resets.remove(&task_id) {
                            log.entries.retain(|entry| entry.seq > seq);
                            s.rt.transcript_revisions.insert(task_id.clone(), seq);
                        }
                        merge_entries_into(&mut log.entries, &entries);
                        log.loaded = true;
                        if s.is_bash() && s.echoes.get(&task_id).is_some_and(|e| entries.iter().any(|entry| {
                            entry.seq > e.after_seq && entry.role == Role::User && entry.content.iter().any(|b| b.message_text().is_some())
                        })) {
                            s.echoes.remove(&task_id);
                            s.release_stop(&task_id, cx);
                            // Le dernier Idle peut être arrivé avant cette relecture.
                            // C'est alors elle qui libère l'envoi suivant.
                            if !s.turn_active(&task_id) && s.queues.contains_key(&task_id) {
                                s.pump(&task_id, false, cx).detach();
                            }
                        }
                        s.changed(cx);
                        // Une session que la fenêtre n'a pas démarrée : son mode et son modèle sont au
                        // journal (celui de Bash depuis `composerProtocol`).
                        if !s.text_only() && s.meta.get(&task_id).is_none_or(|m| m.mode.is_none() || m.model.is_none()) {
                            let mode = s.read_mode(&task_id, cx);
                            if s.reading_service() {
                                s.rt.pending_reads.push(mode.shared());
                            } else {
                                mode.detach();
                            }
                        }
                        if s.is_bash() {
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
                        // La proposition de plan et une décision restée à vérifier sont relues.
                        s.reread_plan(&task_id, cx);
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

    /// Un arrêt différé (`stop_turn`) part quand le harness connaît la tâche et que son message
    /// est au transcript ; le tour déjà fini entre-temps, il n'y a plus rien à arrêter.
    pub(crate) fn release_stop(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if !self.rt.stop_after_start.contains(task_id) || self.rt.starting.contains(task_id) || self.echoes.contains_key(task_id) {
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
        let engine = self.tasks.get(task_id).map(|t| t.engine.clone()).unwrap_or_default();
        let key = self.preview.task_key();
        let read = Self::client(cx).journal(JournalCall {
            limit: 200,
            kinds: Some(
                ["task.created", "task.mode_changed", "task.model_selected", "turn.queued_by_user", "task.engine_changed"]
                    .map(String::from)
                    .to_vec(),
            ),
            task_id: Some(task_id.to_string()),
            ..Default::default()
        });
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let Ok(mut events) = read.await else { return };
            // Un message ne dit pas son moteur : seuls comptent ceux d'après le dernier changement.
            if let Some(switched) = events.iter().filter(|e| e.kind == "task.engine_changed").map(|e| e.seq).max() {
                events.retain(|e| e.kind != "turn.queued_by_user" || e.seq > switched);
            }
            let mode = journaled_mode(&events);
            let model = journaled_model(&events, &engine);
            let _ = this.update(cx, |s, cx| {
                s.preview.remember(key, &events, cx);
                if generation != s.rt.generation || !s.tasks.contains_key(&task_id) {
                    return;
                }
                let meta = s.meta.entry(task_id.clone()).or_default();
                let mut changed = false;
                if let Some(mode) = mode.filter(|_| meta.mode.is_none()) {
                    meta.mode = Some(mode);
                    changed = true;
                }
                // Retenus pour un autre moteur (la session en a changé) : ceux de son moteur les remplacent.
                let other = meta.engine.as_deref().is_some_and(|e| e != engine);
                if let Some(choice) = model.filter(|_| meta.model.is_none() || other) {
                    meta.model = Some(choice.model);
                    meta.effort = if other { choice.effort } else { meta.effort.take().or(choice.effort) };
                    meta.fast = if other { choice.fast } else { meta.fast.take().or(choice.fast) };
                    meta.engine = Some(engine.clone());
                    changed = true;
                }
                // Un choix devenu le mode tenu n'en est plus un.
                if let Some(mode) = mode
                    && s.mode_choice.get(&task_id) == Some(&mode)
                {
                    s.mode_choice.remove(&task_id);
                }
                if changed {
                    s.changed(cx);
                }
            });
        })
    }

    pub fn refreshing_changes(&self, task_id: &str) -> bool {
        self.rt.loading_changes.contains_key(task_id)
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
        if !self.is_bash() || !matches!(self.changes.get(task_id), Some(ChangesSlot::Error { .. })) {
            let data = self.changes.remove(task_id).and_then(ChangesSlot::into_data);
            self.changes.insert(task_id.to_string(), ChangesSlot::Loading { data });
        }
        self.changed(cx);
        let read = Self::client(cx).changes(TaskCall::new(task_id));
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation || s.rt.loading_changes.get(&task_id) != Some(&request) {
                    return;
                }
                s.rt.loading_changes.remove(&task_id);
                let slot = match result {
                    Ok(data) => {
                        // Le même checkpoint peut donner un autre aperçu (troncature, reprise…).
                        // Comparer ici, une fois par réponse acceptée, sans dupliquer les lignes.
                        if s.changes.get(&task_id).and_then(ChangesSlot::data) != Some(&data) {
                            s.rt.changes_revisions.insert(task_id.clone(), request);
                        }
                        ChangesSlot::Ready { data }
                    }
                    Err(error) => ChangesSlot::Error { error, data: s.changes.remove(&task_id).and_then(ChangesSlot::into_data) },
                };
                s.changes.insert(task_id, slot);
                s.changed(cx);
            });
        })
    }

    /// Charge le catalogue d'un moteur (une fois, sauf `force`), sur `instance` si elle est donnée.
    pub fn load_models(&mut self, engine: &str, force: bool, instance: Option<&str>, cx: &mut Context<Self>) -> Task<()> {
        let key = catalog_key(engine, instance);
        if engine.is_empty() || self.rt.loading_models.contains(&key) || (!force && self.models.contains_key(&key)) {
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
        // Bash ne donne que des noms : le Kernel décrit les mêmes modèles, avec leurs efforts, que
        // Bash transmet au moteur.
        let described = (self.is_bash() && !beside).then(|| {
            let provider = &self.engines.iter().find(|e| e.id == engine)?.provider;
            let fast = self.bash_composer && matches!(provider.as_str(), "claude" | "chatgpt");
            self.machine_engines.iter().find(|e| e.provider == *provider && !e.is_api()).map(|e| (e.id.clone(), fast))
        }).flatten();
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
                // Illisible chez le Kernel (version d'OpenCode qu'il ne prend pas) : la liste de Bash.
                Some((described, fast)) => match described.await {
                    Ok(models) if !models.is_empty() => Ok(crate::harness::bash_models(models, fast)),
                    _ => read.await,
                },
                None => read.await,
            };
            let _ = this.update(cx, |s, cx| {
                s.rt.loading_models.remove(&key);
                if generation != s.rt.generation {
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

    /// Vérification de dernière minute : jamais de substitution des autorisations au départ
    /// d'un message, même s'il a été écrit sur un autre protocole ou pour un autre modèle.
    fn check_mode(
        &self,
        mode: PermissionMode,
        engine: &str,
        instance: Option<&str>,
        model: Option<&str>,
    ) -> Result<(), String> {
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
        let modes = self.models.get(&catalog_key(engine, instance)).and_then(|models| {
            let selected = match model {
                Some(id) => models.iter().find(|m| m.id == id),
                None => models.first(),
            };
            selected.map(|m| m.modes.as_slice())
        });
        if !crate::defaults::mode_offered(mode, modes) {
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
        let Some(mode) = mode.or_else(|| meta.and_then(|m| m.mode)) else {
            return if self.is_bash() {
                Err(tr("Choose a permission mode before continuing this Bash session.", "Choisis un mode d’autorisation avant de poursuivre cette session Bash.").into())
            } else {
                Ok(())
            };
        };
        let instance = (target == task.engine && task.instance != task.engine
            && self.engines.iter().any(|e| e.id == target && e.is_api()))
            .then_some(task.instance.as_str());
        let model = match choice {
            Some(c) => c.model.as_deref(),
            None => meta.filter(|m| m.engine.as_deref().is_none_or(|e| e == target)).and_then(|m| m.model.as_deref()),
        };
        self.check_mode(mode, target, instance, model)
    }

    pub(crate) fn resume_workers(&self, task_id: &str, engine: &str, cx: &mut App) -> Option<bool> {
        let workers = crate::defaults::TaskDefaultsStore::global(cx).read(cx).defaults.workers
            && self.worker_engine_issue(engine).is_none()
            && !is_side(&self.catalog, task_id);
        let placement = self.meta.get(task_id).and_then(|m| m.placement);
        crate::defaults::workers_for(workers, placement, self.coordinator_in(task_id).is_some())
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
        self.send_turn_from(task_id, consigne, attachments, mode, choice, engine, account, key, relay, None, true, cx)
    }

    /// [`Self::send_turn`] ; `origin` : le client MCP qui a écrit ce message (US90), envoyé
    /// seulement si l'hôte l'annonce, sur `harness_send` comme sur `harness_resume`. `attended` :
    /// écrit dans la fenêtre, où une personne répond aux cartes ; jamais avec une origine.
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
        if let Err(reason) = self.check_turn_mode(task_id, mode, choice.as_ref(), engine.as_deref()) {
            return Task::ready(Err(reason));
        }
        let target = switch.clone().unwrap_or_else(|| task.engine.clone());
        let meta = self.meta.get(task_id).cloned().unwrap_or_default();
        // Retenus pour la session, s'ils sont de son moteur.
        let kept = meta.choice_for(&task.engine);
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
            None => kept.fast.flatten(),
        };
        // Écrit dans la fenêtre (aucun client MCP, même sans origine annoncée par l'hôte).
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
        let client = Self::client(cx);
        let client = match relay {
            Some(to) => client.for_relay(to),
            None => client,
        };
        let task_id = task_id.to_string();
        let call: futures::future::BoxFuture<'static, Result<Option<TaskView>, String>> =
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
                    task_id: task_id.clone(),
                    engine: target.clone(),
                    account,
                    instance,
                    workers,
                };
                let result = if self.is_bash() { client.bash_resume(resume, task.repo, self.bash_npm_registry) } else { client.resume(resume) };
                result.map(|r| r.map(Some)).boxed()
            } else {
                // Sans compte choisi, le harness prend celui que la tâche a eu sur ce moteur, sinon son
                // défaut ; l'instance suit toujours le compte.
                let account = account.clone().filter(|_| switch.is_some());
                let send = SendCall { turn, idempotency_key: key, task_id: task_id.clone(), engine: switch.clone(), account, instance: None };
                let result = if self.is_bash() { client.bash_send(send, self.bash_npm_registry) } else { client.send(send) };
                result.map(|r| r.map(|_| None)).boxed()
            };
        let generation=self.rt.generation;
        cx.spawn(async move |this, cx| {
            let view = call.await?;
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
                let meta = s.meta.entry(task_id.clone()).or_default();
                meta.engine = Some(target);
                meta.model = model;
                meta.effort = effort;
                meta.fast = fast;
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
        self.begin_start(task, Some(slot), fresh_task_id(), None, correction, cx)
    }

    fn begin_start<R: From<StartOutcome> + 'static>(
        &mut self,
        task: NewTask,
        draft: Option<DraftSlot>,
        task_id: String,
        trial: Option<(crate::new_session::comparison::host::HostFuture<()>, Option<DraftSlot>)>,
        correction: Option<Confirmed>,
        cx: &mut Context<Self>,
    ) -> (String, Task<R>) {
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
        let client = Self::client(cx);
        let bash = self.is_bash();
        let bash_no_project = self.bash_no_project;
        let bash_npm_registry = self.bash_npm_registry;
        let text_only = self.text_only();
        let workers_on = !comparing && crate::defaults::TaskDefaultsStore::global(cx).read(cx).defaults.workers;
        let NewTask {
            repo: project,
            engine,
            placement: chosen,
            mode,
            consigne,
            model,
            effort,
            instance,
            account,
            attachments,
            fast,
            announced,
            side_of,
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
        let guarded = correction.is_some();
        let id = task_id.clone();
        let owner = self.preview.live_key();
        let task = cx.spawn(async move |this, cx| {
            // La demande de démarrage elle-même est partie : seule sa réponse perdue rend la
            // session incertaine, pas celle d'un appel préalable (dossier, placement).
            let mut dispatched = false;
            let started: Result<TaskView, String> = async {
                let validate = |placement: Placement, cx: &mut AsyncApp| {
                    this.update(cx, |s, _| {
                        if s.rt.generation != generation {
                            return Err(tr("The connection changed. Check the mode and try again.", "Connexion modifiée. Vérifie le mode et réessaie.").to_string());
                        }
                        if comparing && (s.read_only_service().is_some() || (client.is_real() && !s.local_trial_contract())) {
                            return Err(tr("The local Kernel is unavailable.", "Le Kernel local est indisponible.").to_string());
                        }
                        s.check_mode(mode, &engine, instance.as_deref(), model.as_deref())?;
                        Ok(s.worker_start_issue(&engine, placement, Some(mode)).is_none())
                    }).map_err(|e| e.to_string())?
                };
                validate(placement, cx)?;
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
                    // L'écran « nouvelle session » a déjà compté ; le Board et les demandes externes, non.
                    if announced.is_none() && placement == Placement::Folder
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
                        } else if let Some(reason) = trial_slot.and_then(|slot| comparison_refusal(slot, cx)) {
                            return Err(reason.into());
                        }
                        dispatched = true;
                        Ok::<_, String>(client.start(start))
                    }).map_err(|e| e.to_string())??;
                    answer.await
                } else {
                    dispatched = true;
                    if bash { client.bash_start(start, bash_npm_registry).await } else { client.start(start).await }
                }
            }
            .await;
            let started = started.and_then(|view| {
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
            let observed = guarded && dispatched && started.is_err() && this.update(cx, |s, _| {
                s.logs.get(&task_id).is_some_and(|l| !l.entries.is_empty())
                    || (s.rt.generation == generation && s.tasks.get(&task_id).is_some_and(|t| t.state != TaskState::Starting))
            }).unwrap_or(true);
            let uncertain = dispatched && started.as_ref().is_err_and(|e| {
                if guarded { observed || !start_refused(e) } else { crate::thread::mission::lost_answer(e) }
            });
            let outcome = match &started {
                Ok(_) => StartOutcome::Admitted { task: task_id.clone(), current: false },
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
                        s.changed(cx);
                        if bash {
                            s.load_changes(&task_id, cx).detach();
                        }
                        // Arrêté pendant le démarrage : l'arrêt part dès que le message est au transcript.
                        s.release_stop(&task_id, cx);
                    }).is_err() {
                        return outcome.into();
                    }
                    // US20 · création confirmée sur cette connexion : actions approuvées « à la
                    // création » de la copie neuve, jamais pour un chat latéral. Hors de la mise à
                    // jour du store (le store des actions le relit) ; une issue ou un refus ne
                    // touche jamais la session.
                    if placement == Placement::Worktree && side_of.is_none() {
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
                                s.release_stop(&task_id, cx);
                                s.changed(cx);
                            } else {
                                s.remove_start(&task_id, draft, guarded, cx);
                            }
                        });
                    }
                    // Réponse perdue : le harness a peut-être démarré la session. Le brouillon
                    // revient, mais un nouvel essai pourrait la doubler : le dire.
                    let e = if guarded && uncertain {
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
        let stop = self.stop_with_ack(task_id, hold, None, cx);
        cx.spawn(async move |_, _| { stop.await; })
    }

    /// Une demande externe vise uniquement le tour approuvé. Elle ne s’étend ni
    /// au prochain envoi de la file ni à l’interruption d’une cellule.
    pub(super) fn stop_with_ack(
        &mut self,
        task_id: &str,
        hold: bool,
        expected: Option<u32>,
        cx: &mut Context<Self>,
    ) -> Task<StopAck> {
        if let Some(turn) = expected
            && (self.visible_turn(task_id) != Some(turn)
                || !self.turn_active(task_id)
                || self.echoes.contains_key(task_id)
                || self.rt.starting.contains(task_id)
                || self.rt.stop_calls.contains_key(task_id)
                || self.following_stop(task_id).is_some()
                || self.queues.get(task_id).is_some_and(|q| q.stop_on_admission.is_some()))
        {
            return Task::ready(StopAck::TurnChanged);
        }
        if hold {
            if let Some(next) = self.following_stop(task_id) {
                self.wait_for_admission(task_id, next.to_string(), cx);
                return Task::ready(StopAck::Unconfirmed);
            }
            if self.queues.get(task_id).is_some_and(|q| q.stop_on_admission.is_some()) {
                return Task::ready(StopAck::Unconfirmed);
            }
        }
        let deferred = self.rt.starting.contains(task_id) || self.echoes.contains_key(task_id);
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
                Err(e) if expected.is_none() && unknown_method(&e, "harness_stop") => {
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
