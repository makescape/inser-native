//! Le tableau d'une mission dans `Missions` (DEV-INS-8, AC-5.4 à AC-5.9) : l'instantané lu, la
//! décision en vol, la réponse perdue, le dernier refus, les alertes. Une seule décision par
//! coordinateur à la fois, pour toutes les fenêtres (le store est global). Une décision n'est
//! envoyée que sur la révision et le curseur affichés, s'ils sont encore ceux de l'instantané,
//! et seulement si l'instantané la permet. Après une reconnexion, une réponse perdue ou un
//! refus, les actions restent inactives jusqu'à la relecture de l'instantané.

use inser_core::i18n::tr;

use gpui_kit::{Context, Task};
use serde_json::Value;

use super::alerts::{AlertRoute, Delivery, MissionAlert};
use super::operator::{
    Decision, DecisionScope, MISSION_STATE, MissionRpc, MissionSnapshot, PermittedAction, decide_params, decision_fingerprint,
    fresh_key, mission_methods_announced, stale_view_text, uncertain_text, unavailable_text, untargeted_text,
};
use super::{Missions, MissionsEvent};
use crate::harness::{PlanAction, PlanControl, harness_client, unknown_method};
use crate::store::{AgentsStore, HarnessLink};
use crate::thread::mission::lost_answer;
use crate::toasts::{ToastOptions, Tone};

/// Ce que le client sait de la capacité `missions` sur ce lien.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum BoardCapability {
    /// Pas encore lue sur ce lien.
    #[default]
    Unknown,
    /// Méthodes non annoncées, ou inconnues du harness : l'onglet garde son comportement.
    Absent,
    /// Annoncées, mais la lecture est refusée (drapeau `missions` coupé…) : comportement historique.
    Refused(String),
    /// Un instantané a été lu (éventuellement `null` : pas de mission pour ce coordinateur).
    Ready,
}

/// Une décision envoyée, ou dont la réponse s'est perdue.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingDecision {
    pub scope: DecisionScope,
    pub action: PermittedAction,
    pub revision: Value,
    pub key: String,
}

/// La révision, le curseur, l'état et la révision proposée montrés à l'utilisateur quand il a
/// cliqué. L'état compte : le Kernel 0.6.x ne donne pas de curseur, et une pause ne change pas
/// la révision.
#[derive(Debug, Clone, PartialEq)]
pub struct ShownView {
    pub revision: Value,
    pub cursor: Option<i64>,
    pub state: String,
    pub proposal: Option<Value>,
}

impl ShownView {
    pub fn of(snapshot: &MissionSnapshot) -> Self {
        Self {
            revision: snapshot.revision.clone(),
            cursor: snapshot.cursor,
            state: snapshot.state.clone(),
            proposal: snapshot.proposal.as_ref().map(|p| p.revision.clone()),
        }
    }
}

/// Par où part une action de la mission (AC-5.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissionRoute {
    /// `harness_plan_control` : pause, reprise, arrêt, quand l'instantané liste l'action et que
    /// la commande est annoncée.
    PlanControl(PlanAction),
    /// `harness_mission_decide` (AC-1.9).
    Decision,
}

/// Pause, reprise et arrêt réutilisent `harness_plan_control` s'il est annoncé (AC-5.6). Sur une
/// vue du Kernel 0.6.x (actions déduites), ils passent par la décision d'opérateur : c'est
/// `decide_mission` qui change l'état de l'exécution, `harness_plan_control` porte sur les plans
/// manuels du coordinateur. Tout le reste est une décision.
pub fn mission_route(snapshot: &MissionSnapshot, action: &str, plan_control_offered: bool) -> MissionRoute {
    let control = match action {
        "pause" => PlanAction::Pause,
        "resume" => PlanAction::Resume,
        "stop" => PlanAction::Stop,
        _ => return MissionRoute::Decision,
    };
    if plan_control_offered && !snapshot.derived { MissionRoute::PlanControl(control) } else { MissionRoute::Decision }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MissionBoard {
    pub capability: BoardCapability,
    pub snapshot: Option<MissionSnapshot>,
    /// Lecture échouée après un instantané : il reste montré, les actions sont inactives.
    pub read_error: Option<String>,
    /// L'époque du lien où l'instantané a été lu ; une autre époque exige une relecture.
    pub epoch: u64,
    pub reading: bool,
    pub acting: Option<PendingDecision>,
    pub uncertain: Option<PendingDecision>,
    /// Le dernier refus du harness, tel quel (AC-5.8).
    pub refusal: Option<String>,
    /// Un refus local, sans appel (vue périmée, capacité absente…).
    pub notice: Option<String>,
    /// La dernière action confirmée par une réponse du harness.
    pub confirmed: Option<String>,
    /// La clé d'une décision dont la réponse s'est perdue, reprise si la même décision est refaite.
    reuse: Option<(String, String)>,
}

impl MissionBoard {
    /// Les actions s'activent sur un instantané lu sur ce lien, sans décision en vol ni incertaine.
    pub fn actions_enabled(&self, epoch: u64) -> bool {
        self.capability == BoardCapability::Ready
            && self.snapshot.is_some()
            && self.epoch == epoch
            && !self.reading_needed()
            && self.acting.is_none()
    }

    fn reading_needed(&self) -> bool {
        self.uncertain.is_some() || self.read_error.is_some()
    }

    /// La mission est pilotée par instantané : l'onglet montre le tableau.
    pub fn live(&self) -> bool {
        self.capability == BoardCapability::Ready && self.snapshot.is_some()
    }
}

impl Missions {
    pub fn board(&self, task_id: &str) -> Option<&MissionBoard> {
        self.boards.get(task_id)
    }

    /// La pastille d'alerte de la session du coordinateur (raccord : la navigation la montre).
    pub fn badged(&self, task_id: &str) -> bool {
        self.badges.contains(task_id)
    }

    pub fn clear_badge(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if self.badges.remove(task_id) {
            cx.notify();
        }
    }

    /// Les alertes d'arrière-plan à remettre en notification système (raccord : l'application
    /// les prend ; aucune notification réelle n'est émise ici).
    pub fn take_system_alerts(&mut self) -> Vec<MissionAlert> {
        std::mem::take(&mut self.system_alerts)
    }

    fn board_ticket(&mut self, task_id: &str) -> u64 {
        let t = self.board_tickets.entry(task_id.into()).or_default();
        *t += 1;
        *t
    }

    fn patch_board(&mut self, task_id: &str, change: impl FnOnce(&mut MissionBoard), cx: &mut Context<Self>) {
        change(self.boards.entry(task_id.into()).or_default());
        cx.emit(MissionsEvent::Changed(task_id.into()));
        cx.notify();
    }

    fn deliver(&mut self, deliveries: Vec<Delivery>, cx: &mut Context<Self>) {
        for d in deliveries {
            match d.route {
                AlertRoute::Foreground => {
                    self.badges.insert(d.alert.task_id.clone());
                    crate::toasts::toast(cx, d.alert.text.clone(), Tone::Info, ToastOptions::default());
                }
                AlertRoute::Background => self.system_alerts.push(d.alert),
            }
        }
    }

    /// Relit l'instantané de la mission du coordinateur `task_id` (AC-5.4), si l'inventaire
    /// annonce les méthodes. `route` : où remettre les alertes nouvelles.
    pub fn read_board(&mut self, task_id: &str, route: AlertRoute, cx: &mut Context<Self>) -> Task<()> {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        if s.link != HarnessLink::Ready || !s.tasks.contains_key(task_id) {
            return Task::ready(());
        }
        let epoch = s.epoch;
        if !mission_methods_announced(s) {
            if self.boards.get(task_id).is_none_or(|b| b.capability != BoardCapability::Absent || b.snapshot.is_some()) {
                self.patch_board(task_id, |b| {
                    *b = MissionBoard { capability: BoardCapability::Absent, epoch, ..Default::default() };
                }, cx);
            }
            return Task::ready(());
        }
        let board = self.boards.entry(task_id.into()).or_default();
        // Une décision en vol relit elle-même à sa réponse. Un refus de lecture tient pour ce lien :
        // le drapeau ne change qu'au redémarrage du harness, donc à une autre époque.
        if board.acting.is_some()
            || (board.epoch == epoch && matches!(board.capability, BoardCapability::Absent | BoardCapability::Refused(_)))
        {
            return Task::ready(());
        }
        board.reading = true;
        let mine = self.board_ticket(task_id);
        let read = MissionRpc(harness_client(cx)).state(task_id);
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |m, cx| {
                if m.board_tickets.get(&task_id) != Some(&mine) {
                    return;
                }
                let s = store.read(cx);
                if s.epoch != epoch || s.link != HarnessLink::Ready || !s.tasks.contains_key(&task_id) {
                    m.patch_board(&task_id, |b| b.reading = false, cx);
                    return;
                }
                let mut deliveries = Vec::new();
                match result {
                    Ok(snapshot) => {
                        if let Some(snap) = &snapshot {
                            deliveries = m.alerts.take(&task_id, snap, route);
                        }
                        m.patch_board(&task_id, |b| {
                            let relued = b.uncertain.take().is_some();
                            b.capability = BoardCapability::Ready;
                            b.snapshot = snapshot;
                            b.read_error = None;
                            b.epoch = epoch;
                            b.reading = false;
                            if relued {
                                b.notice = Some(tr(
                                    "Mission read again after a lost answer. Check its state before deciding again.",
                                    "Mission relue après une réponse perdue : vérifie son état avant de décider à nouveau.",
                                ).into());
                            }
                        }, cx);
                    }
                    Err(e) if unknown_method(&e, MISSION_STATE) => m.patch_board(&task_id, |b| {
                        *b = MissionBoard { capability: BoardCapability::Absent, epoch, ..Default::default() };
                    }, cx),
                    Err(e) => m.patch_board(&task_id, |b| {
                        b.reading = false;
                        if b.capability == BoardCapability::Ready && b.snapshot.is_some() {
                            b.read_error = Some(e);
                        } else if lost_answer(&e) {
                            // Lecture perdue : la capacité reste à établir, la prochaine relecture la tente.
                            b.read_error = Some(e);
                        } else {
                            b.capability = BoardCapability::Refused(e);
                            b.epoch = epoch;
                        }
                    }, cx),
                }
                m.deliver(deliveries, cx);
            });
        })
    }

    /// Une décision d'opérateur (AC-5.5, AC-5.7) sur la vue `shown`. Refusée sans appel si la
    /// vue est périmée, l'action non permise, ou une réponse précédente perdue et non relue.
    pub fn decide(&mut self, task_id: &str, scope: DecisionScope, action: PermittedAction, shown: &ShownView, cx: &mut Context<Self>) -> Task<()> {
        self.decide_with(task_id, scope, action, None, shown, cx)
    }

    /// Répondre à la question du nœud `node` (AC-5.7) : l'action `answer` que l'instantané
    /// permet (avec sa question), plus le texte saisi. Mêmes gardes que [`Self::decide`] ; un
    /// texte vide ou trop long n'envoie rien.
    pub fn answer(&mut self, task_id: &str, node: &str, action: PermittedAction, text: &str, shown: &ShownView, cx: &mut Context<Self>) -> Task<()> {
        self.decide_with(task_id, DecisionScope::Node(node.into()), action, Some(text.to_string()), shown, cx)
    }

    fn decide_with(
        &mut self,
        task_id: &str,
        scope: DecisionScope,
        action: PermittedAction,
        answer: Option<String>,
        shown: &ShownView,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        let epoch = s.epoch;
        if s.link != HarnessLink::Ready || !s.tasks.contains_key(task_id) || !mission_methods_announced(s) {
            self.patch_board(task_id, |b| b.notice = Some(unavailable_text().into()), cx);
            return Task::ready(());
        }
        let board = self.boards.entry(task_id.into()).or_default();
        if board.acting.is_some() {
            return Task::ready(());
        }
        let current = board.snapshot.as_ref().filter(|_| board.actions_enabled(epoch));
        let target = current
            .filter(|snap| ShownView::of(snap) == *shown && snap.permitted(&scope, &action))
            .and_then(|snap| snap.target_revision(&scope).cloned());
        let Some(revision) = target else {
            self.patch_board(task_id, |b| b.notice = Some(stale_view_text().into()), cx);
            return self.read_board(task_id, AlertRoute::Foreground, cx);
        };
        if matches!(scope, DecisionScope::Node(_)) && !action.targeted() {
            self.patch_board(task_id, |b| b.notice = Some(untargeted_text().into()), cx);
            return Task::ready(());
        }
        let fingerprint = decision_fingerprint(task_id, &revision, &action, answer.as_deref());
        let key = match &board.reuse {
            Some((fp, key)) if *fp == fingerprint => key.clone(),
            _ => fresh_key(),
        };
        let decision = Decision { task_id: task_id.into(), revision: revision.clone(), idempotency_key: key.clone(), action: action.clone(), answer };
        if let Err(e) = decide_params(&decision) {
            self.patch_board(task_id, |b| b.notice = Some(e), cx);
            return Task::ready(());
        }
        let pending = PendingDecision { scope, action, revision, key: key.clone() };
        self.patch_board(task_id, |b| {
            b.acting = Some(pending.clone());
            b.reuse = Some((fingerprint, key));
            b.refusal = None;
            b.notice = None;
            b.confirmed = None;
        }, cx);
        // Une lecture partie avant la décision ne doit pas réactiver l'action à son retour.
        self.board_ticket(task_id);
        let send = MissionRpc(harness_client(cx)).decide(&decision);
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let result = send.await;
            let reread = this.update(cx, |m, cx| {
                let s = store.read(cx);
                let same_link = s.epoch == epoch && s.link == HarnessLink::Ready;
                match result {
                    Ok(_) => {
                        let label = super::operator::action_label(&pending.action.action);
                        m.patch_board(&task_id, |b| {
                            b.acting = None;
                            b.reuse = None;
                            b.confirmed = Some(pending.action.action.clone());
                        }, cx);
                        crate::toasts::toast(
                            cx,
                            inser_core::tr_format!("Decision recorded by the harness: {label}", "Décision enregistrée par le harness : {label}"),
                            Tone::Success,
                            ToastOptions::default(),
                        );
                    }
                    // Effet incertain : la même clé resservira si la même décision est refaite.
                    Err(e) if lost_answer(&e) || !same_link => m.patch_board(&task_id, |b| {
                        b.acting = None;
                        b.uncertain = Some(pending);
                        b.notice = Some(uncertain_text().into());
                    }, cx),
                    Err(e) => m.patch_board(&task_id, |b| {
                        b.acting = None;
                        b.reuse = None;
                        b.refusal = Some(e);
                    }, cx),
                }
                m.read_board(&task_id, AlertRoute::Foreground, cx)
            });
            if let Ok(read) = reread {
                read.await;
            }
        })
    }

    /// Pause, reprise ou arrêt d'une mission pilotée (AC-5.6) : `harness_plan_control`, contrat
    /// inchangé (`{taskId, action}`), seulement si l'instantané affiché liste l'action, s'il est
    /// encore à jour et si [`mission_route`] la donne à cette commande. L'arrêt interrompt aussi
    /// le tour du coordinateur : la vue le dit et demande un accord avant d'appeler.
    /// La réussite n'est dite que sur la réponse ; la relecture suit dans tous les cas.
    pub fn control_mission(&mut self, task_id: &str, action: PlanAction, shown: &ShownView, cx: &mut Context<Self>) -> Task<()> {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        let epoch = s.epoch;
        if s.link != HarnessLink::Ready || !s.tasks.contains_key(task_id) || !s.plan_control_offered() || !mission_methods_announced(s) {
            self.patch_board(task_id, |b| b.notice = Some(unavailable_text().into()), cx);
            return Task::ready(());
        }
        let name = match action {
            PlanAction::Pause => "pause",
            PlanAction::Resume => "resume",
            PlanAction::Stop => "stop",
        };
        let board = self.boards.entry(task_id.into()).or_default();
        if board.acting.is_some() {
            return Task::ready(());
        }
        let fresh = board
            .snapshot
            .as_ref()
            .filter(|_| board.actions_enabled(epoch))
            .is_some_and(|snap| {
                ShownView::of(snap) == *shown
                    && snap.actions.iter().any(|a| a.action == name)
                    && mission_route(snap, name, true) == MissionRoute::PlanControl(action)
            });
        if !fresh {
            self.patch_board(task_id, |b| b.notice = Some(stale_view_text().into()), cx);
            return self.read_board(task_id, AlertRoute::Foreground, cx);
        }
        let pending =
            PendingDecision { scope: DecisionScope::Mission, action: PermittedAction::named(name), revision: shown.revision.clone(), key: String::new() };
        self.patch_board(task_id, |b| {
            b.acting = Some(pending.clone());
            b.refusal = None;
            b.notice = None;
            b.confirmed = None;
        }, cx);
        self.board_ticket(task_id);
        let send = harness_client(cx).plan_control(PlanControl { task_id: task_id.into(), action });
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let result = send.await;
            let reread = this.update(cx, |m, cx| {
                let same_link = store.read(cx).epoch == epoch;
                match result {
                    Ok(state) if state.paused == action.leaves_paused() => m.patch_board(&task_id, |b| {
                        b.acting = None;
                        b.confirmed = Some(pending.action.action.clone());
                    }, cx),
                    Err(e) if !lost_answer(&e) && same_link => m.patch_board(&task_id, |b| {
                        b.acting = None;
                        b.refusal = Some(e);
                    }, cx),
                    // Réponse perdue, ou état contraire à la demande : rien n'est dit réussi.
                    _ => m.patch_board(&task_id, |b| {
                        b.acting = None;
                        b.uncertain = Some(pending);
                        b.notice = Some(uncertain_text().into());
                    }, cx),
                }
                m.read_board(&task_id, AlertRoute::Foreground, cx)
            });
            if let Ok(read) = reread {
                read.await;
            }
        })
    }
}
