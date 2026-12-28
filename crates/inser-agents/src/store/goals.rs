//! Objectif borné et vérifié (US29). Après accord sur la cible, les contrôles et les limites,
//! `harness_start.goal` lance une nouvelle session ou `harness_goal_set` définit son objectif.
//! La reprise se décide sur l'état relu auprès de l'hôte, avec les
//! preuves rattachées au point de fichiers courant. Jamais de message `/goal` en double, jamais
//! de nouvel essai à l'aveugle après un effet incertain, aucun appel au budget partagé.
//!
//! Le coût vient du harness. Une preuve n'entre que par [`AgentsStore::record_goal_check`] (source structurée,
//! jamais l'exécution d'une commande proposée par un moteur).

use gpui_kit::{Context, Task};
use inser_core::i18n::tr;
use inser_core::tr_format;

use super::{AgentsStore, HarnessLink};
use crate::harness::{GoalAction, GoalState, PermissionMode, TaskCall, TaskState};
use crate::harness::turn_history::fresh_key;
use crate::thread::goal_words::{goal_call_error, goal_needs_open_session};
use crate::thread::goals::{
    GoalCaps, GoalDefinition, GoalEvidence, GoalLimitRow, GoalStop, GoalSupport, GoalVerdict, agreement_covers, goal_is_open, goal_limit_rows,
    goal_resume_decision, goal_stop, goal_support, goal_verdict, missing_text, resume_refusal_text, same_goal,
};

/// Ce que la fenêtre garde d'un objectif, en plus de l'état relu (`goals`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GoalTrack {
    /// La définition acceptée dans la confirmation : une autre cible exige un nouvel accord.
    pub agreed: Option<GoalDefinition>,
    /// La dernière définition demandée, gardée après un refus pour être corrigée ; jamais
    /// renvoyée seule.
    pub pending: Option<GoalDefinition>,
    /// Une définition attend la réponse de l'hôte : une seconde demande est refusée.
    pub defining: bool,
    /// L'effet d'une définition est inconnu (réponse et relecture perdues) : rien ne repart
    /// avant une relecture réussie.
    pub uncertain: bool,
    /// La demande dont l'effet est inconnu, avec sa clé : la même définition repart avec elle,
    /// le harness n'en pose qu'un objectif (`goalProtocol: 2`).
    pub sent: Option<(GoalDefinition, String)>,
    /// Résultats de contrôle reçus d'une source structurée.
    pub evidence: Vec<GoalEvidence>,
    /// Heure de la dernière relecture réussie.
    pub read_ms: Option<i64>,
}

impl AgentsStore {
    /// Drapeau lu, protocole annoncé et méthodes citées : trois conditions distinctes.
    pub fn goal_support(&self) -> GoalSupport {
        let flag = self.flags.flags.as_ref().and_then(|f| f.iter().find(|f| f.name == "runtime.goal")).map(|f| f.on);
        goal_support(GoalCaps {
            bash: self.is_bash(),
            ready: self.connected && matches!(self.link, HarnessLink::Ready),
            flag,
            protocol: self.goal_protocol,
            methods: self.harness_methods.as_ref(),
        })
    }

    /// L'accord de la confirmation sur cette définition. Il vaut aussi pour la confirmation du
    /// premier objectif de la session.
    pub fn agree_goal(&mut self, task_id: &str, definition: GoalDefinition, cx: &mut Context<Self>) {
        if !self.tasks.contains_key(task_id) {
            return;
        }
        self.goal_tracks.entry(task_id.to_string()).or_default().agreed = Some(definition.normalized());
        self.goals_confirmed.insert(task_id.to_string());
        self.changed(cx);
    }

    /// Le harness rouvre lui-même une session fermée pour son objectif, et reconnaît une demande
    /// rejouée à sa clé.
    pub(super) fn goal_reopens(&self) -> bool {
        self.goal_protocol.unwrap_or(0) >= 2
    }

    /// Un seul départ avec ses bornes. Un hôte plus ancien ignorerait le champ ou la clé.
    pub fn goal_start_offered(&self) -> bool {
        self.goal_support().define.is_ok()
            && self.session_protocols.start_admission_protocol == Some(1)
            && self.session_protocols.start_goal_protocol == Some(1)
    }

    pub fn goal_start_unavailable() -> &'static str {
        tr(
            "This harness can only start a new session with the default goal limits. Use an existing session for custom limits or checks.",
            "Ce harness ne démarre une nouvelle session qu’avec les limites par défaut. Pour choisir les limites ou les contrôles, utilise une session existante.",
        )
    }

    /// Fermée, ou arrêtée sur une erreur : le harness la rouvre de la même façon.
    pub(super) fn session_closed(&self, task_id: &str) -> bool {
        self.tasks.get(task_id).is_some_and(|t| matches!(t.state, TaskState::Closed | TaskState::Failed))
    }

    /// La définition RPC n’envoie pas le mode choisi pour le prochain message.
    pub fn goal_plan_refusal(&self, task_id: &str) -> Option<&'static str> {
        (self.meta.get(task_id).and_then(|m| m.mode) == Some(PermissionMode::Plan)).then(|| tr(
            "This session is still in Plan mode. Send a message in an execution mode before starting a goal.",
            "La session est encore en mode Plan. Envoie un message en mode d’exécution avant de lancer un objectif.",
        ))
    }

    /// `harness_goal_set` sur la définition acceptée, puis relecture du démarrage effectif. Un
    /// refus garde l'objectif antérieur et la définition ; une réponse perdue n'est jamais
    /// rejouée : la relecture dit si l'effet a eu lieu, sinon l'effet reste inconnu.
    pub fn define_goal(&mut self, task_id: &str, definition: GoalDefinition, cx: &mut Context<Self>) -> Task<Result<GoalState, String>> {
        let def = definition.normalized();
        if !self.tasks.contains_key(task_id) {
            return Task::ready(Err(tr_format!("Unknown session: {task_id}", "session inconnue : {task_id}")));
        }
        let busy = self.goal_tracks.get(task_id).is_some_and(|t| t.defining)
            || self.goals.get(task_id).is_some_and(|g| g.acting.is_some());
        if busy {
            return Task::ready(Err(tr(
                "A goal request is already waiting for the harness.",
                "Une demande d’objectif attend déjà la réponse du harness.",
            )
            .into()));
        }
        self.goal_tracks.entry(task_id.to_string()).or_default().pending = Some(def.clone());
        let track = &self.goal_tracks[task_id];
        // La même demande, d'effet inconnu : sa clé la rend sûre à renvoyer.
        let resent = track.sent.clone().filter(|(sent, _)| self.goal_reopens() && *sent == def).map(|(_, key)| key);
        let previous = self.goals.get(task_id).and_then(|g| g.goal.clone());
        let refusal = if let Some(r) = def.refusal() {
            Some(r.to_string())
        } else if let Err(missing) = self.goal_support().define {
            Some(missing_text(&missing))
        } else if let Some(reason) = self.goal_plan_refusal(task_id) {
            Some(reason.to_string())
        } else if track.uncertain && resent.is_none() {
            Some(
                tr(
                    "The previous request’s result is unknown. Reread the goal before trying again.",
                    "Le résultat de la demande précédente est inconnu : relis l’objectif avant de réessayer.",
                )
                .into(),
            )
        } else if track.agreed.as_ref() != Some(&def) {
            Some(
                tr(
                    "Confirm the goal, its checks and its limits first: it needs your agreement before it starts.",
                    "Confirme d’abord l’objectif, ses contrôles et ses limites : il demande ton accord avant de partir.",
                )
                .into(),
            )
        } else if previous.as_ref().is_some_and(|g| goal_is_open(g.status)) {
            Some(
                tr(
                    "This session already has an open goal. Clear it before setting another one.",
                    "Cette session a déjà un objectif ouvert : efface-le avant d’en définir un autre.",
                )
                .into(),
            )
        } else if self.session_closed(task_id) && !self.goal_reopens() {
            Some(goal_needs_open_session().into())
        } else {
            None
        };
        if let Some(message) = refusal {
            self.goals.entry(task_id.to_string()).or_default().error = Some(message.clone());
            self.changed(cx);
            return Task::ready(Err(message));
        }
        let mut call = def.call(task_id);
        if self.goal_reopens() {
            let key = resent.unwrap_or_else(|| fresh_key("goal-set"));
            call.attended = Some(true);
            call.idempotency_key = Some(key.clone());
            self.goal_tracks.entry(task_id.to_string()).or_default().sent = Some((def.clone(), key));
        }
        self.goal_tracks.entry(task_id.to_string()).or_default().defining = true;
        self.goals.entry(task_id.to_string()).or_default().error = None;
        self.changed(cx);
        let generation = self.rt.generation;
        // Preuve d'identité d'une définition relue après un échec : créée après cet envoi.
        let sent_ms = crate::now_ms();
        let call = Self::client(cx).goal_set(call);
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let result = call.await;
            // Toujours relire : le démarrage effectif, ou l'effet d'une réponse perdue.
            let read = this.update(cx, |_, cx| Self::client(cx).goal_get(TaskCall::new(task_id.clone()))).ok();
            let reread = match read {
                Some(read) => Some(read.await),
                None => None,
            };
            this.update(cx, |s, cx| {
                let track = s.goal_tracks.entry(task_id.clone()).or_default();
                track.defining = false;
                if generation != s.rt.generation || !s.tasks.contains_key(&task_id) {
                    track.uncertain = true;
                    s.changed(cx);
                    return Err(tr(
                        "The connection changed before the answer: the result is unknown. Reread the goal before trying again.",
                        "La connexion a changé avant la réponse : le résultat est inconnu. Relis l’objectif avant de réessayer.",
                    )
                    .to_string());
                }
                // Sans réponse, un objectif relu ne vaut cette définition que s'il en respecte
                // l'accord (cible, contrôles, limites), n'est pas celui d'avant et a été créé
                // après l'envoi. Un objectif déjà ouvert ailleurs n'est jamais pris pour le nôtre.
                let applied = |g: &GoalState| {
                    agreement_covers(&def, g) && previous.as_ref().is_none_or(|p| p.id != g.id) && g.created_ms >= sent_ms
                };
                let mut notice = None;
                let (goal, out) = match (result, reread) {
                    (Ok(goal), Some(Ok(Some(read)))) if read.id == goal.id => (Some(read.clone()), Ok(read)),
                    // La relecture fait foi, même vide : l'objectif a pu être effacé ou remplacé
                    // entre la définition et la relecture. La définition a bien eu lieu.
                    (Ok(goal), Some(Ok(read))) => {
                        notice = Some(
                            tr(
                                "The goal was set, then changed or cleared elsewhere before it could be reread. The current state is shown.",
                                "L’objectif a été défini, puis modifié ou effacé ailleurs avant sa relecture. L’état actuel est affiché.",
                            )
                            .to_string(),
                        );
                        (read, Ok(goal))
                    }
                    // Relecture en échec : la réponse de la définition reste la meilleure preuve.
                    (Ok(goal), _) => (Some(goal.clone()), Ok(goal)),
                    (Err(e), Some(Ok(read))) => match read.clone().filter(applied) {
                        Some(goal) => (Some(goal.clone()), Ok(goal)),
                        None => (read, Err(goal_call_error(&e))),
                    },
                    (Err(e), _) => {
                        track.uncertain = true;
                        let e = goal_call_error(&e);
                        let message = if track.sent.is_some() {
                            tr_format!(
                                "{e} Its effect is unknown. Confirm the same goal again: it will only be set once.",
                                "{e} Son effet est inconnu. Confirme à nouveau le même objectif : il ne sera posé qu’une fois."
                            )
                        } else {
                            tr_format!(
                                "{e} Its effect is unknown. Reread the goal before trying again.",
                                "{e} Son effet est inconnu. Relis l’objectif avant de réessayer."
                            )
                        };
                        s.goals.entry(task_id.clone()).or_default().error = Some(message.clone());
                        s.changed(cx);
                        return Err(message);
                    }
                };
                let track = s.goal_tracks.entry(task_id.clone()).or_default();
                track.uncertain = false;
                track.sent = None;
                track.read_ms = Some(crate::now_ms());
                if out.is_ok() {
                    track.pending = None;
                }
                let slot = s.goals.entry(task_id.clone()).or_default();
                slot.goal = goal;
                slot.error = out.as_ref().err().cloned().or(notice);
                s.changed(cx);
                out
            })
            .unwrap_or_else(|e| Err(e.to_string()))
        })
    }

    /// Le clic peut arriver sur une ancienne image, y compris après reconnexion ou remplacement
    /// par un objectif identique. Un accord n'est enregistré que sur la carte encore courante.
    pub fn goal_card_action(
        &mut self, task_id: &str, epoch: u64, shown: &GoalState, action: GoalAction, confirmed: bool, cx: &mut Context<Self>,
    ) -> Task<Option<String>> {
        if self.epoch != epoch || !self.tasks.contains_key(task_id) || self.is_bash()
            || !self.goals.get(task_id).is_some_and(|s| s.acting.is_none() && s.goal.as_ref().is_some_and(|current| {
                same_goal(shown, current) && shown.status == current.status && shown.limits == current.limits
            }))
        {
            return Task::ready(None);
        }
        if action == GoalAction::Resume && confirmed {
            self.agree_goal(task_id, GoalDefinition::from_state(shown), cx);
        }
        self.recheck_goal_action(task_id, action, self.session_closed(task_id), cx)
    }

    /// L'état réel est relu avant une commande de carte ou une reprise. Un changement de
    /// cible arrête toute commande. Les limites et le quota ne bloquent que la reprise.
    pub(super) fn recheck_goal_action(
        &mut self, task_id: &str, action: GoalAction, closed: bool, cx: &mut Context<Self>,
    ) -> Task<Option<String>> {
        let support = self.goal_support();
        if let Err(missing) = support.read.and(support.control) {
            let message = missing_text(&missing);
            self.goals.entry(task_id.to_string()).or_default().error = Some(message.clone());
            self.changed(cx);
            return Task::ready(Some(message));
        }
        let seen = self.goals.get(task_id).and_then(|g| g.goal.clone());
        let agreed = self.goal_tracks.get(task_id).and_then(|t| t.agreed.clone());
        let quota = self.goal_quota_reached(task_id);
        let slot = self.goals.entry(task_id.to_string()).or_default();
        slot.acting = Some(action);
        slot.error = None;
        self.changed(cx);
        let generation = self.rt.generation;
        let read = Self::client(cx).goal_get(TaskCall::new(task_id));
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let reread = read.await;
            let next = this.update(cx, |s, cx| {
                if generation != s.rt.generation || !s.tasks.contains_key(&task_id) {
                    return Err(None);
                }
                let slot = s.goals.entry(task_id.clone()).or_default();
                slot.acting = None;
                if seen.as_ref().is_some_and(|a| slot.goal.as_ref().is_none_or(|b| !same_goal(a, b))) {
                    s.changed(cx);
                    return Err(None);
                }
                let goal = match reread {
                    Ok(goal) => goal,
                    Err(e) => {
                        let e = goal_call_error(&e);
                        let message = if action == GoalAction::Resume {
                            tr_format!(
                                "The goal status couldn’t be reread, so it wasn’t resumed. {e}",
                                "L’état de l’objectif n’a pas pu être relu : il n’est pas repris. {e}"
                            )
                        } else {
                            tr_format!("Couldn’t check the goal. No action was sent. {e}", "Vérification de l’objectif impossible. Aucune action envoyée. {e}")
                        };
                        slot.error = Some(message.clone());
                        s.changed(cx);
                        return Err(Some(message));
                    }
                };
                slot.goal = goal.clone();
                if let Some(track) = s.goal_tracks.get_mut(&task_id) {
                    track.read_ms = Some(crate::now_ms());
                    track.uncertain = false;
                    track.sent = None;
                }
                if action != GoalAction::Resume {
                    if !seen.as_ref().zip(goal.as_ref()).is_some_and(|(a, b)| same_goal(a, b)) {
                        let message = tr(
                            "The goal changed. Check the current goal before trying again.",
                            "L’objectif a changé. Vérifie l’objectif actuel avant de réessayer.",
                        ).to_string();
                        s.goals.entry(task_id.clone()).or_default().error = Some(message.clone());
                        s.changed(cx);
                        return Err(Some(message));
                    }
                    return Ok(s.control_goal(&task_id, action, cx));
                }
                let decision = goal_resume_decision(seen.as_ref(), goal.as_ref(), agreed.as_ref(), crate::now_ms(), quota);
                if let Err(refusal) = decision {
                    let message = resume_refusal_text(&refusal);
                    s.goals.entry(task_id.clone()).or_default().error = Some(message.clone());
                    s.changed(cx);
                    return Err(Some(message));
                }
                s.changed(cx);
                if closed && !s.goal_reopens() {
                    return Err(s.resume_goal_by_message(&task_id, cx));
                }
                Ok(s.control_goal(&task_id, GoalAction::Resume, cx))
            });
            match next {
                Ok(Ok(control)) => control.await,
                Ok(Err(out)) => out,
                Err(e) => Some(e.to_string()),
            }
        })
    }

    /// Un résultat de contrôle reçu d'une source structurée ; un résultat sans révision est gardé
    /// mais ne prouve rien.
    pub fn record_goal_check(&mut self, task_id: &str, evidence: GoalEvidence, cx: &mut Context<Self>) {
        if !self.tasks.contains_key(task_id) {
            return;
        }
        self.goal_tracks.entry(task_id.to_string()).or_default().evidence.push(evidence);
        self.changed(cx);
    }

    /// Le point de fichiers courant de la session (`harness_changes`).
    pub fn goal_revision(&self, task_id: &str) -> Option<String> {
        self.changes.get(task_id).and_then(|c| c.data()).and_then(|d| d.checkpoint.clone())
    }

    /// Le quota du moteur de la session est épuisé (un relais est proposé).
    pub fn goal_quota_reached(&self, task_id: &str) -> bool {
        self.quota_offers.contains_key(task_id)
    }

    pub fn goal_verdict_of(&self, task_id: &str) -> Option<GoalVerdict> {
        let goal = self.goals.get(task_id)?.goal.as_ref()?;
        let evidence = self.goal_tracks.get(task_id).map(|t| t.evidence.as_slice()).unwrap_or_default();
        Some(goal_verdict(goal, evidence, self.goal_revision(task_id).as_deref()))
    }

    pub fn goal_stop_of(&self, task_id: &str) -> Option<GoalStop> {
        let goal = self.goals.get(task_id)?.goal.as_ref()?;
        goal_stop(goal, crate::now_ms(), self.goal_quota_reached(task_id))
    }

    /// Limites demandées (accord) et appliquées (état relu), consommation.
    pub fn goal_limit_rows_of(&self, task_id: &str) -> Vec<GoalLimitRow> {
        let asked = self.goal_tracks.get(task_id).and_then(|t| t.agreed.as_ref().or(t.pending.as_ref())).map(|d| &d.limits);
        let goal = self.goals.get(task_id).and_then(|g| g.goal.as_ref());
        goal_limit_rows(asked, goal, crate::now_ms())
    }
}
