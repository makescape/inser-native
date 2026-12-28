//! Quota d'abonnement épuisé : l'utilisateur peut choisir un autre abonnement.
//!
//! Le harness dit la cause d'un tour refusé au journal (`turn.failed`, `refusal.kind: quota`), de la
//! même façon pour Kernel et Bash (0.5.1). Seul ce refus compte : une surcharge, une coupure ou un
//! plafond de dépense ne font jamais changer de compte.
//!
//! - L'ordre : les comptes Claude tels que listés (login du CLI d'abord), puis Codex, puis Grok.
//!   Jamais un moteur facturé à l'usage.
//! - Changer de compte ou de moteur demande toujours un accord pour la destination affichée.
//!   La file reste suspendue jusqu'à « Reprendre ». Une nouvelle session garde son compte choisi.
//! - Après une action, seule une demande de continuation peut partir, sans rejouer le message.
//! - Dans le fil existant (US51), la confirmation n'est offerte que si l'hôte annonce le
//!   changement de moteur et l'admission par clé (`idempotencyProtocol`) : un seul message
//!   explicite part vers la destination confirmée (`confirmedTo`), sous une seule clé.

use std::collections::BTreeSet;

use inser_core::harness::schedule::SCHEDULED_TIME_LIMIT_ERROR;
use inser_core::i18n::tr;
use inser_core::tr_format;
use serde_json::Value;

use super::*;
use crate::compose::drafts::DraftFile;
use crate::compose::queue::{Destination, Hold};
use crate::compose::storage::storage_error;
use crate::harness::{Block, Role};
use crate::model_choice::ModelChoice;
use crate::settings::setup::account_name;
use crate::thread::notices::user_stop_error;
use crate::usage::{account_target, effective_account, usage_key};

pub mod preview;

/// Sans heure de réouverture connue, le compte est réessayé après ce délai.
const UNKNOWN_RESET_MS: i64 = 15 * 60_000;

/// Les fournisseurs d'abonnement, dans l'ordre de relais.
const ORDER: [&str; 3] = ["claude", "chatgpt", "grok"];

/// Une fenêtre épuisée, telle que le refus l'a dite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct UsedUp {
    limit: Option<String>,
    until: i64,
}

/// Le dernier message parti d'une session, gardé jusqu'à la fin de son tour.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct SentMessage {
    /// Sa clé (`start:<tâche>` pour le premier message) : le relais ne renvoie que celui du tour refusé.
    pub id: String,
    /// Origine du premier envoi normal. La réponse RPC peut libérer l'emplacement
    /// avant que le processus du moteur n'ait réussi son démarrage.
    pub initial_draft: Option<(DraftSlot, Option<String>)>,
    /// Référence portée par le démarrage contrôlé, jamais déduite du texte.
    pub correction: Option<String>,
    pub text: String,
    pub files: Vec<DraftFile>,
    pub mode: Option<PermissionMode>,
    /// US90 · le client MCP qui l'a écrit, tel qu'il est parti (rien sans annonce de l'hôte) :
    /// son renvoi inchangé le garde, la demande de continuation rédigée ici jamais.
    pub origin: Option<crate::harness::MessageOrigin>,
    /// Écrit dans la fenêtre : son renvoi dit au harness qu'une personne répond aux cartes.
    pub attended: bool,
}

/// Ce que le harness a répondu à l'envoi d'un message de la file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Admission {
    /// Pas encore de réponse (ou réponse perdue, à vérifier au journal).
    Pending,
    Admitted,
    /// Refusé : le tour qui finit n'est pas le sien.
    Refused,
}

/// L'étape du relais qui n'a pu se faire : rien n'est parti.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RelayFailure {
    /// La suspension des messages en attente n'a pu être écrite.
    Hold,
    /// Le harness ne sait pas changer de moteur.
    Move,
    /// Le message explicite n'a pu être écrit dans la file.
    Enqueue,
    /// Un relais confirmé est déjà dans la file : jamais deux, jamais réutilisé.
    Pending,
}

/// Le tour refusé est-il celui du dernier message parti ?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    Same,
    Other,
    /// La réponse à son envoi n'est pas encore connue : décider à son admission.
    Unresolved,
}

/// Un abonnement sur lequel une session peut continuer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayTarget {
    pub engine: String,
    pub account: Option<String>,
    /// « personal », « Codex » : ce que dit le bouton.
    pub label: String,
    provider: String,
    key: String,
}

/// Ce que le compositeur propose après un quota épuisé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaOffer {
    /// « Quota hebdomadaire épuisé sur CLI sign-in. Réouverture jeu. 14:00. »
    pub cause: String,
    pub to: RelayTarget,
    origin: String,
    generation: u64,
    /// Le message refusé repart ; sinon, la suite est demandée.
    resend: bool,
    /// La vue et la confirmation partagent les pièces jointes du tour refusé.
    sent: Option<Rc<SentMessage>>,
    /// Le numéro du tour refusé, tel que le journal le donne : seul un tour de l'utilisateur
    /// postérieur, réussi, dispense de renvoyer la demande refusée (`offer_resend`).
    turn: Option<i64>,
    /// Le journal a prouvé ce tour réussi ([`AgentsStore::check_served`]).
    served: bool,
    /// Des messages partis depuis le refus attendent leur verdict (US51) : au premier admis, la
    /// proposition tombe ; tous refusés, elle revient avec le suivi du tour refusé.
    awaiting: Option<Awaiting>,
}

/// Les messages partis pendant une proposition de quota, et le suivi du tour refusé qu'ils ont
/// remplacé.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Awaiting {
    /// Sans verdict encore : en vol ou incertains.
    pending: BTreeSet<String>,
    /// Refusés depuis : si le suivi courant (`rt.sent`) est l'un d'eux, il revient au tour refusé.
    refused: BTreeSet<String>,
    sent: Option<Rc<SentMessage>>,
    admission: Option<(String, Admission)>,
}

impl QuotaOffer {
    /// Le texte de confirmation décrit l'envoi sans inclure la consigne ni les pièces elles-mêmes.
    pub fn confirmation(&self) -> String {
        let detail = if self.resend {
            let count = self.sent.as_ref().map_or(0, |sent| sent.files.len());
            tr_format!(
                "Resend the last message and its attachments ({count}) using {}?",
                "Renvoyer le dernier message et ses pièces jointes ({count}) avec {} ?",
                self.to.label
            )
        } else {
            tr_format!("Ask {} to continue this session?", "Demander à {} de poursuivre cette session ?", self.to.label)
        };
        tr_format!(
            "{detail} This account may receive the session context and use its quota. Queued messages stay paused.",
            "{detail} Ce compte pourra recevoir le contexte de la session et utiliser son quota. Les messages en file resteront en pause."
        )
    }
}

/// Le dernier tour a-t-il lancé un outil ? Après le dernier message de l'utilisateur.
fn acted(entries: &[Entry]) -> bool {
    let asked = entries.iter().rposition(|e| e.role == Role::User && e.content.iter().any(|b| b.message_text().is_some()));
    entries[asked.map_or(0, |i| i + 1)..].iter().any(|e| e.content.iter().any(|b| matches!(b, Block::ToolUse { .. })))
}

/// Un refus de quota relu au journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct QuotaRefusal {
    /// Son `seq` au journal : jamais deux relais pour lui.
    pub seq: i64,
    /// La fenêtre épuisée (`seven_day`, `five_hour`…).
    pub limit: Option<String>,
    pub resets: Option<i64>,
    /// Le numéro du tour refusé.
    pub turn: Option<i64>,
}

/// Le refus de quota du dernier tour, s'il a fini par là.
fn quota_refusal(events: &[JournalEvent]) -> Option<QuotaRefusal> {
    let last = events.iter().filter(|e| matches!(e.kind.as_str(), "turn.started" | "turn.failed")).max_by_key(|e| e.seq)?;
    // Le moteur peut encore rapporter un refus quand le noyau a interrompu le tour.
    if last.payload.get("reason").and_then(Value::as_str) == Some("interrupted")
        || last.payload.get("error").and_then(Value::as_str) == Some(SCHEDULED_TIME_LIMIT_ERROR)
    {
        return None;
    }
    let refusal = last.payload.get("refusal").filter(|_| last.kind == "turn.failed")?;
    (refusal.get("kind").and_then(Value::as_str) == Some("quota")).then(|| QuotaRefusal {
        seq: last.seq,
        limit: refusal.get("limit").and_then(Value::as_str).map(str::to_string),
        resets: refusal.get("resetsAtMs").and_then(Value::as_i64),
        turn: last.turn,
    })
}

/// Un tour de l'utilisateur postérieur au tour `refused` a réussi : son message au fil, le
/// `turn.finished` de ce même tour au journal.
fn user_turn_after(entries: &[Entry], events: &[JournalEvent], refused: i64) -> bool {
    let asked = |turn: i64| entries.iter().any(|e| e.role == Role::User && e.turn == Some(turn) && e.content.iter().any(|b| b.message_text().is_some()));
    events.iter().filter(|e| e.kind == "turn.finished").filter_map(|e| e.turn.filter(|t| *t > refused)).any(asked)
}

/// La demande de poursuite qu'Inser prépare quand aucun message n'est renvoyé.
pub(super) fn continue_text() -> &'static str {
    tr("Continue where you left off.", "Continue là où tu t’es arrêté.")
}

fn cause_text(limit: Option<&str>, from: &str, resets: Option<i64>, now: i64) -> String {
    let limit = limit.unwrap_or_default();
    let cause = if limit.starts_with("seven_day") || limit.ends_with("-secondary") {
        tr_format!("Weekly quota used up on {from}.", "Quota hebdomadaire épuisé sur {from}.")
    } else if limit.starts_with("five_hour") || limit.ends_with("-primary") {
        tr_format!("5-hour quota used up on {from}.", "Quota de 5 h épuisé sur {from}.")
    } else {
        tr_format!("Quota used up on {from}.", "Quota épuisé sur {from}.")
    };
    match resets.filter(|at| *at > now) {
        Some(at) => format!("{cause} {}", tr_format!("It resets {}.", "Réouverture {}.", crate::usage::reset_label(at, now))),
        None => cause,
    }
}

impl AgentsStore {
    /// Les abonnements des sessions, dans l'ordre de relais. Seuls ceux que le harness a lus
    /// connectés : un compte dont on ne sait rien n'est jamais choisi tout seul.
    fn relay_chain(&self) -> Vec<RelayTarget> {
        self.relay_targets(false)
    }

    /// Les abonnements lus connectés, dans l'ordre de relais. `all` : tous les comptes
    /// sélectionnables de chaque moteur, pour vérifier directement une destination confirmée
    /// (US51) ; sinon la chaîne du relais automatique, où seul Claude propose tous les siens.
    pub(super) fn relay_targets(&self, all: bool) -> Vec<RelayTarget> {
        let mut out = Vec::new();
        for provider in ORDER {
            let session = self.engines.iter().find(|e| e.provider == provider && !e.is_api() && !e.trial && e.enabled != Some(false));
            let machine = self.settings_engines().iter().find(|e| e.provider == provider && !e.is_api());
            let (Some(session), Some(machine)) = (session, machine) else { continue };
            let listed = self.session_accounts(&session.id);
            // Sans identifiant explicite, le Kernel peut réutiliser un ancien compte de la
            // session. Bash, lui, n'accepte que le login du CLI hors du sélecteur Claude.
            let cli_only = self.is_bash() && listed.is_empty() && machine.accounts;
            let targets = if cli_only {
                self.accounts_of(&machine.id).into_iter().filter(|a| a.account.id == "cli").map(Some).collect()
            } else if (all || provider == "claude") && !listed.is_empty() {
                listed.into_iter().map(Some).collect()
            } else if session.accounts || machine.accounts || !listed.is_empty() {
                effective_account(&listed, None).into_iter().map(Some).collect()
            } else {
                vec![None]
            };
            for served in targets {
                let id = served.map(|a| a.account.id.as_str());
                let key = usage_key(&account_target(machine, id));
                if !self.usage.get(&key).and_then(|u| u.view.as_ref()).is_some_and(|v| v.connected) {
                    continue;
                }
                let account = id.filter(|_| !cli_only).map(str::to_string);
                let label = served.map_or_else(|| session.name.clone(), |a| format!("{} · {}", session.name, account_name(&a.account)));
                out.push(RelayTarget { engine: session.id.clone(), account, label, provider: provider.into(), key });
            }
        }
        out
    }

    /// Le compte de compteur `key` a-t-il encore du quota pour `model` ?
    fn has_quota(&self, key: &str, model: Option<&str>, now: i64) -> bool {
        let refused = self.rt.used_up.get(key).is_some_and(|u| u.until > now && UsageWindow::stops(u.limit.as_deref(), model));
        let full = self
            .usage
            .get(key)
            .and_then(|u| u.view.as_ref())
            .is_some_and(|v| v.windows.iter().any(|w| w.exhausted_for(model, now)));
        !refused && !full
    }

    /// Le prochain abonnement qui a du quota, hors `current`. Un modèle de Claude ne dit rien d'un
    /// autre fournisseur.
    fn next_relay(&self, current: &str, model: Option<&str>, now: i64) -> Option<RelayTarget> {
        self.relay_chain().into_iter().find(|t| t.key != current && self.has_quota(&t.key, model.filter(|_| t.provider == "claude"), now))
    }

    /// Le harness admet un message une seule fois par clé (`idempotencyProtocol` ≥ 1).
    pub fn idempotency_offered(&self) -> bool {
        self.session_protocols.idempotency_protocol.unwrap_or(0) >= 1
    }

    /// Pourquoi la confirmation d'un relais dans ce fil n'est pas offerte (`None` : offerte). Il
    /// faut le changement de moteur et, hors Bash, l'admission par clé. Sous Bash, seul le relais
    /// de quota se confirme (sa règle d'avant US51) ; un choix manuel y reste un envoi ordinaire.
    pub fn relay_confirmation_unavailable(&self, kind: preview::RelayKind) -> Option<&'static str> {
        if !self.engine_switch_offered() {
            return Some(crate::store::engine_switch_update());
        }
        if self.is_bash() {
            return (kind == preview::RelayKind::Manual).then(|| tr(
                "Bash: this confirmation is not offered. Your next message goes to the selected engine.",
                "Bash : cette confirmation n’est pas offerte. Ton prochain message part vers le moteur choisi.",
            ));
        }
        if !self.idempotency_offered() {
            return Some(tr(
                "This harness does not announce single admission of messages (idempotencyProtocol). Confirmation is not offered: update the harness.",
                "Ce harness n’annonce pas l’admission unique des messages (idempotencyProtocol). La confirmation n’est pas offerte : mets à jour le harness.",
            ));
        }
        None
    }

    /// La file peut attendre un écho ou survivre à une déconnexion. Une destination
    /// devenue indisponible ne doit jamais profiter d'un compte de repli.
    /// Le compte confirmé est vérifié directement, quel que soit le moteur (US51).
    pub(super) fn confirmed_account(&self, to: &Destination, model: Option<&str>) -> Option<inser_core::harness::RelayAccount> {
        use inser_core::harness::{HarnessKind, RelayAccount};
        let target = self.relay_targets(true).into_iter().find(|t| {
            t.engine == to.engine && t.account == to.account
                && self.has_quota(&t.key, model.filter(|_| t.provider == "claude"), crate::now_ms())
        })?;
        Some(RelayAccount {
            kind: if self.is_bash() { HarnessKind::Bash } else { HarnessKind::Kernel },
            provider: target.provider,
            engine: target.engine,
            account: target.account,
        })
    }

    /// Suggestion de compte pour l'affichage. Elle ne modifie ni le choix ni la destination.
    pub fn account_with_quota(&self, engine: &str, preferred: Option<String>, model: Option<&str>) -> Option<String> {
        let now = crate::now_ms();
        let Some(shown) = self.account_on(engine, preferred.as_deref()) else { return preferred };
        let chain = self.relay_chain();
        let Some(current) = chain.iter().find(|t| t.engine == engine && t.account.as_deref() == Some(shown.account.id.as_str())) else {
            return preferred;
        };
        if self.has_quota(&current.key, model, now) {
            return preferred;
        }
        match chain.iter().find(|t| t.engine == engine && t.key != current.key && self.has_quota(&t.key, model, now)) {
            Some(next) => next.account.clone(),
            None => preferred,
        }
    }

    /// Un tour a fini en erreur : s'il a été refusé faute de quota, la session peut être poursuivie ailleurs.
    pub(super) fn check_quota(&mut self, task_id: &str, error: &str, cx: &mut Context<Self>) {
        // Un travailleur suit son coordinateur, que le harness mène.
        if error == SCHEDULED_TIME_LIMIT_ERROR || user_stop_error(error) || self.worker_session(task_id) {
            return;
        }
        let (generation, client, bash) = (self.rt.generation, Self::client(cx), self.is_bash());
        // Le message de ce tour, relevé à sa fin : un envoi parti depuis n'est pas le sien.
        let ended = self.rt.sent.get(task_id).cloned();
        // Son envoi est encore sans réponse : le compte qui a servi n'est connu qu'à son
        // admission (un changement de compte ou de moteur en vol s'applique alors). L'examen
        // reprend là (`admission_known`), avant que le compte relevé ici ou le choix encore en
        // attente ne fassent écarter le refus.
        if self.same_turn(task_id, ended.as_ref()) == Turn::Unresolved {
            self.rt.deferred_quota.insert(task_id.to_string(), (generation, error.to_string()));
            return;
        }
        let Some(origin) = self.session_usage(task_id).map(|t| usage_key(&t)) else { return };
        let (task_id, error) = (task_id.to_string(), error.to_string());
        cx.spawn(async move |this, cx| {
            let call = JournalCall {
                limit: 4,
                kinds: Some(vec!["turn.started".into(), "turn.failed".into()]),
                task_id: Some(task_id.clone()),
                ..Default::default()
            };
            let Some(refusal) = client.journal(call).await.ok().as_deref().and_then(quota_refusal) else { return };
            let seq = refusal.seq;
            // Le fil de Bash se relit à part : sa dernière version dit si un outil a tourné.
            let entries = if bash { client.bash_transcript(&task_id).await.ok() } else { None };
            let _ = this.update(cx, |s, cx| {
                let idle = s.tasks.get(&task_id).is_some_and(|t| !matches!(t.state, TaskState::Starting | TaskState::Running));
                // Un refus n'est traité qu'une fois, même relu par deux fins de tour.
                if generation != s.rt.generation
                    || !idle
                    || s.pending_engine(&task_id).is_some()
                    || !s.session_usage(&task_id).is_some_and(|t| usage_key(&t) == origin)
                    || !s.rt.quota_seen.get(&task_id).is_none_or(|seen| seq > *seen)
                {
                    return;
                }
                match s.same_turn(&task_id, ended.as_ref()) {
                    Turn::Other => return,
                    // Le tour a pu finir avant la réponse à l'envoi : la décision attend son
                    // admission (voir `admission_known`), sans être perdue ni prise trop tôt.
                    Turn::Unresolved => {
                        s.rt.deferred_quota.insert(task_id.clone(), (generation, error));
                        return;
                    }
                    Turn::Same => {}
                }
                s.rt.deferred_quota.remove(&task_id);
                s.rt.quota_seen.insert(task_id.clone(), seq);
                let acted = match &entries {
                    Some(entries) => acted(entries),
                    // Illisible : dans le doute, rien n'est rejoué.
                    None => bash || s.logs.get(&task_id).is_none_or(|l| acted(&l.entries)),
                };
                s.quota_used_up(&task_id, refusal, acted, ended, cx);
            });
        })
        .detach();
    }

    /// La réponse à l'envoi du message `id` est connue. Admis, un refus de quota relu avant
    /// cette réponse est réexaminé ; refusé, il n'appartient pas à ce message.
    pub(super) fn admission_known(&mut self, task_id: &str, id: &str, admission: Admission, cx: &mut Context<Self>) {
        let current = match self.rt.admissions.get_mut(task_id) {
            Some((sent, known)) if sent == id => {
                *known = admission;
                true
            }
            _ => false,
        };
        self.settle_offer(task_id, id, admission, cx);
        if !current || admission == Admission::Pending {
            return;
        }
        let deferred = self.rt.deferred_quota.remove(task_id);
        if admission == Admission::Admitted
            && let Some((generation, error)) = deferred
            && generation == self.rt.generation
        {
            self.check_quota(task_id, &error, cx);
        }
    }

    /// Un message part pendant une proposition de quota (US51) : elle attend aussi son verdict. Le
    /// suivi du tour refusé est noté au premier message parti, et gardé pour les suivants.
    pub(super) fn await_admission(&mut self, task_id: &str, id: &str) {
        let (sent, admission) = (self.rt.sent.get(task_id).cloned(), self.rt.admissions.get(task_id).cloned());
        let Some(offer) = self.quota_offers.get_mut(task_id) else { return };
        let awaiting = offer.awaiting.get_or_insert_with(|| Awaiting { pending: BTreeSet::new(), refused: BTreeSet::new(), sent, admission });
        // Un message refusé renvoyé (même clé) attend de nouveau son verdict.
        awaiting.refused.remove(id);
        awaiting.pending.insert(id.to_string());
        self.touch_relay(task_id);
    }

    /// Le verdict d'un message parti pendant une proposition de quota : admis, elle tombe ; refusé,
    /// elle attend les autres, puis revient au dernier refus, avec le suivi du tour refusé si le
    /// suivi courant est celui d'un de ces messages refusés.
    fn settle_offer(&mut self, task_id: &str, id: &str, admission: Admission, cx: &mut Context<Self>) {
        let Some(offer) = self.quota_offers.get_mut(task_id) else { return };
        let Some(awaiting) = offer.awaiting.as_mut().filter(|a| a.pending.contains(id)) else { return };
        match admission {
            Admission::Pending => return,
            Admission::Admitted => {
                self.quota_offers.remove(task_id);
            }
            Admission::Refused => {
                awaiting.pending.remove(id);
                awaiting.refused.insert(id.to_string());
                if !awaiting.pending.is_empty() {
                    return;
                }
                let Some(awaiting) = offer.awaiting.take() else { return };
                if self.rt.sent.get(task_id).is_some_and(|m| awaiting.refused.contains(&m.id)) {
                    match awaiting.sent {
                        Some(sent) => self.rt.sent.insert(task_id.to_string(), sent),
                        None => self.rt.sent.remove(task_id),
                    };
                    match awaiting.admission {
                        Some(known) => self.rt.admissions.insert(task_id.to_string(), known),
                        None => self.rt.admissions.remove(task_id),
                    };
                }
            }
        }
        self.touch_relay(task_id);
        self.changed(cx);
    }

    /// La lecture du journal peut finir après un autre envoi. Un message refusé (moteur
    /// occupé), même retiré depuis de la file, n'appartient pas au tour qui se termine ; un
    /// message encore sans réponse laisse la question ouverte.
    fn same_turn(&self, task_id: &str, sent: Option<&Rc<SentMessage>>) -> Turn {
        use crate::compose::queue::QueueState;
        match (self.rt.sent.get(task_id), sent) {
            (None, None) => {}
            (Some(current), Some(ended)) if Rc::ptr_eq(current, ended) => {}
            _ => return Turn::Other,
        }
        let belongs = |id: &str| sent.is_some_and(|m| m.id == id);
        // Un autre message en vol ou incertain : le tour qui finit est peut-être le sien.
        let items = self.queues.get(task_id).map(|q| q.items.as_slice()).unwrap_or_default();
        if items.iter().any(|m| !belongs(&m.id) && matches!(m.state, QueueState::Flying | QueueState::Uncertain)) {
            return Turn::Other;
        }
        if self.echoes.get(task_id).is_some_and(|echo| !belongs(&echo.id)) {
            return Turn::Other;
        }
        // Le premier message d'une session ne passe pas par la file : admis au démarrage.
        let admission = sent.and_then(|m| self.rt.admissions.get(task_id).filter(|(id, _)| *id == m.id)).map(|(_, a)| *a);
        let unresolved = items.iter().any(|m| belongs(&m.id) && matches!(m.state, QueueState::Flying | QueueState::Uncertain));
        match admission {
            Some(Admission::Refused) => Turn::Other,
            Some(Admission::Pending) if unresolved => Turn::Unresolved,
            // Sans réponse et plus en file : rien ne dit qu'il a été admis.
            Some(Admission::Pending) => Turn::Other,
            // Admis, il n'est plus en file ; encore là (en attente), il n'est pas parti.
            Some(Admission::Admitted) | None if items.iter().any(|m| belongs(&m.id)) => Turn::Other,
            Some(Admission::Admitted) | None => Turn::Same,
        }
    }

    /// Ce que le relais de `offer` enverrait maintenant : `Some(true)` le message refusé,
    /// `Some(false)` une demande de poursuite, `None` rien (un autre message est parti ou attend
    /// sa réponse). Un tour clos depuis le refus efface le suivi de son message (`rt.sent`), sans
    /// rien dire de plus : une réduction du contexte le fait aussi. Seul un vrai tour de
    /// l'utilisateur, réussi après lui, dispense de renvoyer la demande refusée et ses pièces
    /// jointes (la renvoyer rejouerait alors une demande servie) ; dans le doute, elle repart.
    pub(super) fn offer_resend(&self, task_id: &str, offer: &QuotaOffer) -> Option<bool> {
        use crate::compose::queue::QueueState;
        match self.same_turn(task_id, offer.sent.as_ref()) {
            Turn::Same => Some(offer.resend && offer.sent.is_some()),
            Turn::Unresolved => None,
            Turn::Other => {
                let items = self.queues.get(task_id).map(|q| q.items.as_slice()).unwrap_or_default();
                let settled = offer.sent.is_some()
                    && !self.rt.sent.contains_key(task_id)
                    && !self.echoes.contains_key(task_id)
                    && !items.iter().any(|m| matches!(m.state, QueueState::Flying | QueueState::Uncertain));
                settled.then_some(offer.resend && !offer.served)
            }
        }
    }

    fn quota_used_up(
        &mut self,
        task_id: &str,
        refusal: QuotaRefusal,
        acted: bool,
        ended: Option<Rc<SentMessage>>,
        cx: &mut Context<Self>,
    ) {
        let QuotaRefusal { limit, resets, turn, .. } = refusal;
        let now = crate::now_ms();
        let Some(current) = self.session_usage(task_id).map(|t| usage_key(&t)) else { return };
        let until = resets.filter(|at| *at > now).unwrap_or(now + UNKNOWN_RESET_MS);
        self.rt.used_up.insert(current.clone(), UsedUp { limit: limit.clone(), until });
        let cause = cause_text(limit.as_deref(), &self.subscription_name(task_id), resets, now);
        let model = self.task_choice(task_id).model;
        let Some(to) = self.next_relay(&current, model.as_deref(), now) else { return };
        if !self.engine_switch_offered() {
            return;
        }
        let resend = !acted && ended.as_ref().is_some_and(|sent| sent.correction.is_none());
        let offer = QuotaOffer { cause, to, origin: current, generation: self.rt.generation, resend, sent: ended, turn, served: false, awaiting: None };
        self.quota_offers.insert(task_id.to_string(), offer);
        self.touch_relay(task_id);
        self.changed(cx);
    }

    /// Le compte de la session s'il a un nom à lui, sinon son moteur.
    fn subscription_name(&self, task_id: &str) -> String {
        if let Some(account) = self.session_account(task_id) {
            return account_name(&account.account);
        }
        let engine = self.tasks.get(task_id).map(|t| t.engine.clone()).unwrap_or_default();
        self.engines.iter().find(|e| e.id == engine).map_or(engine, |e| e.name.clone())
    }

    /// L’écho du premier tour ne vaut pas accusé. Même après rapprochement,
    /// seul un message de poursuite peut être proposé, sans les pièces.
    fn correction_pending(&self, task_id: &str, cx: &mut App) -> Option<&'static str> {
        use crate::review::actions::correction::{PrCorrections, Stage};
        let offer = self.quota_offers.get(task_id)?;
        let id = offer.sent.as_ref()?.correction.as_deref()?;
        let fixes = PrCorrections::global(cx);
        let received = fixes.read(cx).ledger.record(id).is_some_and(|r| {
            r.proposal.key.profile == self.draft_profile() && matches!(&r.stage, Stage::Admitted { task, .. } if task == task_id)
        });
        (!received).then(|| tr(
            "Start unconfirmed. Check the thread from the original session card before continuing.",
            "Démarrage non confirmé. Vérifie le fil depuis la fiche de la session d’origine avant de continuer.",
        ))
    }

    /// « Continuer sur … » : le bouton du compositeur.
    /// `true` : le relais attend son admission vers la destination confirmée ; sinon rien n'est parti.
    pub fn accept_quota_offer(&mut self, task_id: &str, cx: &mut Context<Self>) -> bool {
        if let Some(reason) = self.correction_pending(task_id, cx) {
            Self::fail(cx, reason);
            return false;
        }
        // Un relais déjà en file : refusé sans consommer la proposition (US51).
        if let Some(reason) = self.quota_offers.contains_key(task_id).then(|| self.relay_in_queue(task_id)).flatten() {
            Self::fail(cx, reason);
            return false;
        }
        let Some(offer) = self.quota_offers.remove(task_id) else { return false };
        self.touch_relay(task_id);
        self.changed(cx);
        // La file gardée est relue (et réconciliée) avant tout examen : vide en mémoire faute
        // d'avoir pu la lire, elle cacherait des messages en attente que le relais doit suspendre.
        self.load_queue(cx);
        if !self.rt.queue_loaded {
            Self::fail(cx, tr_format!(
                "The saved queue cannot be read. Nothing was sent to {}. Try again once it can be read.",
                "La file gardée est illisible. Rien n’a été envoyé sur {}. Réessaie quand elle pourra être relue.",
                offer.to.label
            ));
            self.keep_offer(task_id, offer, cx);
            return false;
        }
        // Une confirmation n'autorise ni une nouvelle consigne ni une destination de remplacement.
        let resend = self.offer_resend(task_id, &offer);
        let valid = self.connected && self.link == HarnessLink::Ready && self.rt.generation == offer.generation
            && self.tasks.get(task_id).is_some_and(|t| matches!(t.state, TaskState::Idle | TaskState::Failed))
            && self.relay_confirmation_unavailable(preview::RelayKind::Quota).is_none() && self.pending_engine(task_id).is_none()
            && self.session_usage(task_id).is_some_and(|t| usage_key(&t) == offer.origin)
            && self.relay_chain().contains(&offer.to)
            && self.has_quota(
                &offer.to.key,
                self.task_choice(task_id).model.as_deref().filter(|_| offer.to.provider == "claude"),
                crate::now_ms(),
            )
            && resend.is_some();
        if !valid {
            Self::fail(cx, tr(
                "The session or account changed. Nothing was sent. Check the account and try again.",
                "La session ou le compte a changé. Rien n’a été envoyé. Vérifie le compte puis réessaie.",
            ));
            // Rien n'est déposé : la proposition reste, à relire (US51).
            self.keep_offer(task_id, offer, cx);
            return false;
        }
        self.relay(task_id, offer, resend == Some(true), cx)
    }

    pub fn dismiss_quota_offer(&mut self, task_id: &str, cx: &mut Context<Self>) {
        if self.quota_offers.remove(task_id).is_some() {
            self.touch_relay(task_id);
            self.changed(cx);
        }
    }

    fn relay(&mut self, task_id: &str, offer: QuotaOffer, resend: bool, cx: &mut Context<Self>) -> bool {
        // Le mode que l'aperçu montre (US51).
        let mode = self.relay_mode(task_id, offer.sent.as_deref());
        // Le renvoi inchangé garde l'origine du message ; la demande de continuation n'en a jamais
        // (US90).
        // La continuation suit l'accord donné dans la fenêtre.
        let (text, files, origin, attended) = match offer.sent.as_ref().filter(|_| resend) {
            Some(sent) => (sent.text.clone(), sent.files.clone(), sent.origin.clone(), sent.attended),
            None => (continue_text().to_string(), Vec::new(), None, true),
        };
        // Seul l'échec du tour refusé devient la pause du relais (US51).
        let answers = offer.sent.as_ref().map(|s| s.id.clone());
        match self.relay_to(task_id, &offer.to, ComposedMessage { text, files, mode, choice: TurnChoice::default() }, answers.as_deref(), origin, attended, cx) {
            Ok(()) => true,
            Err(failure) => {
                if failure == RelayFailure::Enqueue {
                    self.engine_choice.remove(task_id);
                }
                self.keep_offer(task_id, offer, cx);
                false
            }
        }
    }

    /// Un seul relais à la fois (US51) : tant qu'un relais confirmé est en file, quel que soit son
    /// état, aucun autre ne se confirme. Ce qu'il faut en faire.
    pub(super) fn relay_in_queue(&self, task_id: &str) -> Option<&'static str> {
        use crate::compose::queue::QueueState;
        let queue = self.queues.get(task_id)?;
        if queue.guiding() {
            return Some(tr("Check the queued instruction before switching accounts.",
                "Vérifie la consigne de la file avant de changer de compte."));
        }
        let m = queue.items.iter().find(|m| m.confirmed_to.is_some())?;
        Some(match m.state {
            QueueState::Flying | QueueState::Guiding { .. } => tr("A relay is being sent. Wait for its answer.", "Un relais est en cours d’envoi. Attends sa réponse."),
            QueueState::Uncertain => tr(
                "A relay in the queue may already have been received. Check it or remove it first.",
                "Un relais en file a peut-être déjà été reçu. Vérifie-le ou retire-le d’abord.",
            ),
            QueueState::Waiting | QueueState::Absent => tr(
                "A relay is already in the queue. Send it from the queue, or use “Edit” to put its text and attachments back in your draft.",
                "Un relais est déjà en file. Envoie-le depuis la file, ou « Modifier » remet son texte et ses pièces jointes dans le brouillon.",
            ),
        })
    }

    /// Le relais confirmé vers `to`, dans ce fil : les messages qui attendaient, écrits pour la
    /// destination d'avant, restent en pause jusqu'à « Reprendre » ; `message` part devant eux et
    /// seul, vers `to` seulement (`confirmedTo`). Une pause impossible à écrire arrête le relais.
    /// `answers` : le message du tour de quota auquel il répond ; seul l'échec de ce tour devient la
    /// pause. Refusé ensuite, rien n'est parti : la marque et la suspension d'avant reviennent.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn relay_to(
        &mut self,
        task_id: &str,
        to: &RelayTarget,
        message: ComposedMessage,
        answers: Option<&str>,
        origin: Option<MessageOrigin>,
        attended: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), RelayFailure> {
        use crate::compose::queue::{KEPT_PAUSE, QueueState, waiting_count};
        if let Some(reason) = self.relay_in_queue(task_id) {
            Self::fail(cx, reason);
            return Err(RelayFailure::Pending);
        }
        // La pause devient celle de la confirmation (l'« Annuler » d'un aperçu ne la lève plus), et
        // l'échec du tour de quota auquel le relais répond aussi ; un autre échec, ou un refus au
        // motif dit, garde le sien.
        let before = self.queues.get(task_id).map(|q| (q.relay_pause, q.hold, q.failed_by.clone()));
        if self.queues.get(task_id).is_some_and(|q| waiting_count(Some(q)) > 0 || q.relay_pause.is_some())
            && let Err(e) = self.change_queue(task_id, cx, |q| {
                let refused = q.items.iter().any(|m| m.state == QueueState::Waiting && m.reason.is_some());
                let converts = !refused && answers.is_some() && q.failed_by.as_deref() == answers;
                SessionQueue { relay_pause: Some(KEPT_PAUSE), hold: q.hold.filter(|h| *h != Hold::Failed || !converts), ..q.clone() }
            })
        {
            #[cfg(test)]
            if std::mem::take(&mut self.rt.revoke_after_pause_failure) {
                self.service_link.as_mut().unwrap().writer = false;
            }
            // Rien n'est parti : pas de pause, la suspension de l'écriture refusée reste.
            if let Some((pause, _, _)) = before {
                self.restore_failed_pause(task_id, pause);
            }
            Self::fail(cx, tr_format!("Not continued on {}: {}", "Pas de suite sur {} : {}", to.label, storage_error(&e)));
            return Err(RelayFailure::Hold);
        }
        if !self.move_to(task_id, to, cx) {
            self.restore_pause(task_id, before, cx);
            return Err(RelayFailure::Move);
        }
        let choice = self.task_choice(task_id);
        // Devant et prioritaire, même si l'écho du tour précédent attend encore la relecture du
        // transcript (Bash) : il part dès qu'elle arrive, les messages en pause restant derrière.
        // La destination confirmée part avec lui : un autre choix fait d'ici là suspend la file.
        // Le libellé gardé et affiché masque une adresse, comme l'aperçu.
        let confirmed = Destination { engine: to.engine.clone(), account: to.account.clone(), label: preview::mask_label(&to.label) };
        if !self.enqueue_message(task_id, ComposedMessage { choice, ..message }, Some(confirmed), origin, attended, cx) {
            self.restore_pause(task_id, before, cx);
            return Err(RelayFailure::Enqueue);
        }
        Ok(())
    }

    /// Un relais refusé après la pause de sa confirmation : la marque de l'aperçu, la suspension et
    /// son origine d'avant reviennent, sur disque aussi (« Annuler » et « Reprendre » marchent).
    fn restore_pause(&mut self, task_id: &str, before: Option<(Option<u64>, Option<Hold>, Option<String>)>, cx: &mut Context<Self>) {
        let Some((relay_pause, hold, failed_by)) = before else { return };
        if self.queues.get(task_id).is_some_and(|q| q.relay_pause != relay_pause || q.hold != hold) {
            self.change_or_fail(task_id, cx, |q| SessionQueue { relay_pause, hold, failed_by, ..q.clone() });
        }
    }

    /// Après une fin de tour, une proposition de quota apprend du journal si un tour de
    /// l'utilisateur a réussi depuis le refus ([`user_turn_after`], [`Self::offer_resend`]).
    pub(super) fn check_served(&mut self, task_id: &str, cx: &mut Context<Self>) {
        let Some(refused) = self.quota_offers.get(task_id).filter(|o| !o.served).and_then(|o| o.turn) else { return };
        if !self.tasks.get(task_id).is_some_and(|t| t.state == TaskState::Idle && t.error.is_none()) {
            return;
        }
        let (client, generation, task_id) = (Self::client(cx), self.rt.generation, task_id.to_string());
        cx.spawn(async move |this, cx| {
            let call = JournalCall { limit: 20, kinds: Some(vec!["turn.finished".into()]), task_id: Some(task_id.clone()), ..Default::default() };
            let Ok(events) = client.journal(call).await else { return };
            let _ = this.update(cx, |s, cx| {
                let served = generation == s.rt.generation && s.logs.get(&task_id).is_some_and(|l| user_turn_after(&l.entries, &events, refused));
                if let Some(offer) = s.quota_offers.get_mut(&task_id).filter(|o| served && o.turn == Some(refused)) {
                    offer.served = true;
                    s.touch_relay(&task_id);
                    s.changed(cx);
                }
            });
        })
        .detach();
    }

    /// Rien n'est parti : le bouton revient, pour réessayer une fois le stockage rétabli.
    fn keep_offer(&mut self, task_id: &str, offer: QuotaOffer, cx: &mut Context<Self>) {
        self.quota_offers.insert(task_id.into(), offer);
        self.touch_relay(task_id);
        self.changed(cx);
    }

    /// Choisit `to` pour le prochain message ; `false` : le harness ne sait pas en changer.
    fn move_to(&mut self, task_id: &str, to: &RelayTarget, cx: &mut Context<Self>) -> bool {
        if !self.engine_switch_offered() {
            return false;
        }
        let shown = self.task_choice(task_id);
        let leaving = ModelChoice { model: shown.model, effort: shown.effort };
        self.choose_engine(task_id, &to.engine, to.account.as_deref(), leaving, cx);
        self.pending_engine(task_id).is_some()
    }
}

#[test]
fn duree_regle_ignore_un_refus_de_quota_residuel() {
    let mut end = JournalEvent {
        seq: 4, ts_ms: 10, task_id: "a".into(), turn: Some(1), kind: "turn.failed".into(),
        payload: serde_json::json!({
            "error": inser_core::harness::schedule::SCHEDULED_TIME_LIMIT_ERROR,
            "reason": "interrupted", "refusal": {"kind": "quota"}
        }).as_object().unwrap().clone(),
    };
    assert!(quota_refusal(std::slice::from_ref(&end)).is_none());
    end.payload.remove("error");
    assert!(quota_refusal(std::slice::from_ref(&end)).is_none());
    end.payload.remove("reason");
    assert!(quota_refusal(&[end]).is_some());
}
