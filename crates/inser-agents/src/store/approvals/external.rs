//! US43 · demandes d'action d'un client MCP, approuvées une fois sur le bureau
//! (`ControlMcp::decide`). Chacune est revérifiée ici contre l'état du store (profil, lien,
//! session, projet, tour), puis exécutée par le **chemin local** existant : nouvelle session
//! (`begin_task`), message (`queue_message`), guidage du tour (`steer_turn`), arrêt ciblé (`stop_observed`).
//! Aucune autre méthode n'est atteignable. Une demande admise est réglée une fois
//! (`ControlMcp::settle`) ; un effet incertain reste « indéterminé », jamais rejoué.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::{Context, Global, Task};
use inser_core::control_mcp::{ActionKind, Admission, ControlMcp, RequestId, RequestRefusal, Settlement};

use crate::catalog::is_archived;
use crate::settings::mcp::control::control_project_key;
use crate::harness::{MessageOrigin, PermissionMode};
use crate::store::{AgentsStore, ComposedMessage, HarnessLink, NewTask, SteerOffer, SteerOutcome, SteerPhase, TurnChoice};

/// US90 · l'origine d'une demande admise, que l'hôte garde avec le message : le nom local du
/// client (borné et sans contrôle dès l'autorisation) et l'identifiant opaque de la demande,
/// jamais sa `requestKey`. Ne part que si l'hôte l'annonce (`AgentsStore::origin_to_send`).
fn external_origin(a: &Admission) -> Option<MessageOrigin> {
    MessageOrigin::new(&a.client_name, a.id.as_str())
}

/// Les guidages admis par cette fenêtre : demande → (session, tentative de guidage locale).
#[derive(Default)]
struct ExternalGuides(HashMap<RequestId, (String, Option<String>)>);

impl Global for ExternalGuides {}

impl AgentsStore {
    pub(crate) fn forget_external_guides(cx: &mut gpui_kit::App) {
        if cx.has_global::<ExternalGuides>() {
            cx.global_mut::<ExternalGuides>().0.clear();
        }
    }

    /// Le chemin du projet `key` connu d'Inser (projets ajoutés, puis dossiers des sessions).
    fn external_project(&self, key: &str) -> Option<String> {
        self.projects
            .iter()
            .chain(self.tasks.values().map(|t| &t.repo))
            .find(|p| !p.trim().is_empty() && control_project_key(p) == key)
            .cloned()
    }

    /// Ce qui doit tenir dans le store au moment de l'effet.
    fn external_target(&self, a: &Admission) -> Result<(), RequestRefusal> {
        if self.link != HarnessLink::Ready || self.read_only_service().is_some() {
            return Err(RequestRefusal::TargetUnavailable);
        }
        if self.draft_profile() != a.profile {
            return Err(RequestRefusal::ProfileChanged);
        }
        let Some(id) = a.session.as_deref() else {
            return self.external_project(&a.project).map(|_| ()).ok_or(RequestRefusal::TargetUnavailable);
        };
        let Some(task) = self.tasks.get(id) else { return Err(RequestRefusal::TargetUnavailable) };
        if task.repo.trim().is_empty() || control_project_key(&task.repo) != a.project || is_archived(&self.catalog, id) {
            return Err(RequestRefusal::TargetUnavailable);
        }
        match a.kind {
            ActionKind::GuideTurn | ActionKind::StopTurn if a.turn.is_none() || self.visible_turn(id) != a.turn => Err(RequestRefusal::TurnChanged),
            ActionKind::GuideTurn => match self.steer_offer(id) {
                SteerOffer::Ready { turn } if Some(turn) == a.turn => Ok(()),
                _ => Err(RequestRefusal::NotSupported),
            },
            ActionKind::StopTurn if !self.can_stop_turn(id) || self.stopping_turn(id) => Err(RequestRefusal::TurnChanged),
            _ => Ok(()),
        }
    }

    /// Admet les demandes externes approuvées sur le bureau, par les chemins locaux. La tâche
    /// rendue finit quand les créations et arrêts lancés ont répondu ; les guidages se règlent
    /// à leur accusé ([`Self::reconcile_external`]).
    pub fn admit_external(&mut self, server: &Arc<ControlMcp>, cx: &mut Context<Self>) -> Task<()> {
        let mut waiting: Vec<Task<()>> = Vec::new();
        for a in server.take_admissions() {
            if let Err(reason) = self.external_target(&a) {
                server.settle(&a.id, Settlement::Refused(reason));
                continue;
            }
            match a.kind {
                ActionKind::CreateSession => waiting.push(self.external_create(server.clone(), a, cx)),
                ActionKind::SendMessage => {
                    let id = a.session.clone().unwrap_or_default();
                    let message = ComposedMessage { text: a.text.clone(), files: vec![], mode: None, choice: TurnChoice::default() };
                    // Écrit puis envoyé ou mis en file, comme un message tapé ; `false` : rien n'est parti.
                    let outcome = if self.queue_message_from(&id, message, external_origin(&a), cx) {
                        Settlement::Done { session: None }
                    } else {
                        Settlement::Refused(RequestRefusal::EngineRefused)
                    };
                    server.settle(&a.id, outcome);
                }
                ActionKind::GuideTurn => self.external_guide(server, a, cx),
                ActionKind::StopTurn => {
                    let id = a.session.clone().unwrap_or_default();
                    use crate::store::connect::StopAck;
                    let Some(target) = a.stop_target.filter(|t| Some(t.turn) == a.turn) else {
                        server.settle(&a.id, Settlement::Refused(RequestRefusal::TurnChanged));
                        continue;
                    };
                    let stop = self.stop_observed(&id, target, cx);
                    let server = server.clone();
                    waiting.push(cx.spawn(async move |_, _| {
                        let outcome = match stop.await {
                            StopAck::Confirmed => Settlement::Done { session: None },
                            StopAck::TurnChanged => Settlement::Refused(RequestRefusal::TurnChanged),
                            StopAck::Unsupported => Settlement::Refused(RequestRefusal::NotSupported),
                            StopAck::Unconfirmed => Settlement::Indeterminate,
                        };
                        server.settle(&a.id, outcome);
                    }));
                }
            }
        }
        cx.spawn(async move |_, _| {
            for t in waiting {
                t.await;
            }
        })
    }

    /// Une session avec les réglages par défaut de l'utilisateur, jamais en accès complet.
    fn external_create(&mut self, server: Arc<ControlMcp>, a: Admission, cx: &mut Context<Self>) -> Task<()> {
        let defaults = crate::defaults::TaskDefaultsStore::global(cx).read(cx).defaults.clone();
        let engine = defaults
            .engine
            .clone()
            .filter(|e| self.engines.iter().any(|x| &x.id == e))
            .or_else(|| self.engines.first().map(|e| e.id.clone()));
        let (Some(engine), Some(repo)) = (engine, self.external_project(&a.project)) else {
            server.settle(&a.id, Settlement::Refused(RequestRefusal::TargetUnavailable));
            return Task::ready(());
        };
        let mode = match defaults.mode {
            PermissionMode::Full => PermissionMode::Auto,
            m => m,
        };
        let task = NewTask {
            repo: Some(repo),
            placement: Some(self.start_placement(&engine, Some(mode), defaults.workers)),
            engine,
            mode: Some(mode),
            consigne: a.text.clone(),
            origin: external_origin(&a),
            external: true,
            ..Default::default()
        };
        let (id, started) = self.begin_task(task, cx);
        // Refusée sur-le-champ (aucune vue provisoire) : rien n'est parti.
        if !(self.rt.starting.contains(&id) || self.tasks.contains_key(&id)) {
            server.settle(&a.id, Settlement::Refused(RequestRefusal::EngineRefused));
            return Task::ready(());
        }
        cx.spawn(async move |_, _| {
            // Seule la réponse du harness fait foi. La vue provisoire peut survivre à une perte
            // du lien (gardée en échec) sans qu'aucune session existe : jamais un succès.
            let outcome = match started.await {
                Some(id) => Settlement::Done { session: Some(id) },
                // Réponse perdue ou refus : la session a pu partir. Jamais renvoyée.
                None => Settlement::Indeterminate,
            };
            server.settle(&a.id, outcome);
        })
    }

    /// Le guidage du tour observé, par « Guider ce tour » : tout est revalidé par `steer_turn`.
    fn external_guide(&mut self, server: &Arc<ControlMcp>, a: Admission, cx: &mut Context<Self>) {
        let id = a.session.clone().unwrap_or_default();
        let turn = a.turn.unwrap_or_default();
        self.dismiss_steer_notice(&id, cx);
        match self.steer_turn_from(&id, turn, &a.text, 0, external_origin(&a), cx) {
            Err(_) => {
                let reason = if self.visible_turn(&id) != Some(turn) { RequestRefusal::TurnChanged } else { RequestRefusal::EngineRefused };
                server.settle(&a.id, Settlement::Refused(reason));
            }
            Ok(()) => {
                let attempt = self.steering.intents.get(&id).map(|i| i.attempt.clone());
                cx.default_global::<ExternalGuides>().0.insert(a.id.clone(), (id, attempt));
                // L'accusé peut être déjà là.
                self.reconcile_external(server, cx);
            }
        }
    }

    /// Règle les guidages admis par cette fenêtre d'après leur accusé : reçu → fait ; refus du
    /// moteur → refusé ; sans preuve → indéterminé, jamais renvoyé.
    pub fn reconcile_external(&mut self, server: &ControlMcp, cx: &mut Context<Self>) {
        if !cx.has_global::<ExternalGuides>() {
            return;
        }
        for r in server.in_flight() {
            if r.kind != ActionKind::GuideTurn {
                continue;
            }
            let Some((task, attempt)) = cx.global::<ExternalGuides>().0.get(&r.id).cloned() else { continue };
            let outcome = match self.steering.intents.get(&task) {
                Some(i) if Some(&i.attempt) == attempt.as_ref() && i.phase == SteerPhase::Sending => continue,
                Some(i) if Some(&i.attempt) == attempt.as_ref() => Settlement::Indeterminate,
                // Le résultat gardé, même si son avis n'est plus montré.
                _ => match self.steering.notices.get(&task).map(|n| n.outcome) {
                    Some(SteerOutcome::Received) => Settlement::Done { session: None },
                    Some(SteerOutcome::Unavailable) => Settlement::Refused(RequestRefusal::TurnChanged),
                    Some(SteerOutcome::Unsupported) => Settlement::Refused(RequestRefusal::NotSupported),
                    Some(SteerOutcome::Busy | SteerOutcome::Rejected | SteerOutcome::Refused) => Settlement::Refused(RequestRefusal::EngineRefused),
                    None => Settlement::Indeterminate,
                },
            };
            server.settle(&r.id, outcome);
            cx.global_mut::<ExternalGuides>().0.remove(&r.id);
        }
    }
}
