//! Le suivi des exécutions admises par l'hôte réel : décisions en attente, durée maximale, fin et
//! coût connu, lus chez le Kernel et rapportés au moteur ([`Scheduler::observe`],
//! [`Scheduler::finish_because`]). Le Kernel ne connaît aucune limite de temps : c'est ce suivi qui
//! arrête un tour trop long.
use super::engine::Scheduler;
use super::upstream::{KernelCalls, UpstreamHost, task_id, wire_key};
use super::{Clock, EndReason, Outcome, RunStatus};
use crate::i18n::tr;
use serde_json::{Value, json};
use std::collections::HashMap;

/// Délai conseillé entre deux passages.
pub const FOLLOW_EVERY_MS: i64 = 5_000;
/// Un tour qui travaille est relu à ce rythme : sa session peut enchaîner sur un autre message.
const REREAD_MS: i64 = 30_000;
/// Au-delà, le temps entre deux passages est une veille du poste, pas du travail.
const STEP_MAX_MS: i64 = 30_000;
/// Passages sans fin lisible avant de conclure à une interruption.
const SILENT_MAX: u8 = 3;
/// Événements rendus par une lecture du journal ; à cette borne, la lecture peut être incomplète.
const PAGE: usize = 2000;
/// Ce que dit l'erreur d'un tour arrêté (« turn stopped before its end: stopped by
/// the user »), quand il s'arrête avant que son moteur n'ait été interrompu.
const USER_STOP: &str = "stopped by the user";

#[derive(Debug, Default, Clone)]
struct Work {
    worked_ms: i64,
    seen_ms: Option<i64>,
    read_ms: Option<i64>,
    first: Option<First>,
    stopped: bool,
    silent: u8,
}

/// Ce que le suivi retient entre deux passages. Perdu avec le propriétaire, comme les tours qu'il
/// mesure : le Kernel s'arrête avec lui.
#[derive(Debug, Default)]
pub struct Follow(HashMap<String, Work>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct First {
    created: i64,
    created_ms: i64,
    started: i64,
}

enum Turn {
    Starting,
    NotStarted,
    Open(First),
    Ended { first: First, status: RunStatus, reason: Option<EndReason>, cost_micros: Option<u64> },
}

/// Seule la fin du premier tour déjà rattaché à sa clé donne le motif, même si
/// le propriétaire n’a pas reçu l’accusé d’arrêt. Un texte libre n’est pas une preuve.
fn turn_result(end: &Value) -> (RunStatus, Option<EndReason>) {
    let error = end.pointer("/payload/error").and_then(Value::as_str);
    let interrupted = end.pointer("/payload/reason").and_then(Value::as_str) == Some("interrupted");
    match end["kind"].as_str() {
        Some("turn.finished") => (RunStatus::Succeeded, None),
        Some("turn.failed") if interrupted && error == Some(super::SCHEDULED_TIME_LIMIT_ERROR) => (RunStatus::Failed, Some(EndReason::TimeLimit)),
        Some("turn.failed") if matches!(error, Some(USER_STOP | "turn stopped before its end: stopped by the user")) => {
            (RunStatus::Cancelled, Some(EndReason::StoppedByUser))
        }
        Some("turn.failed") if !interrupted => (RunStatus::Failed, None),
        _ => (RunStatus::Cancelled, Some(EndReason::Interrupted)),
    }
}

fn stop_params(task: &str, first: First, scheduled_key: Option<&str>) -> Value {
    let mut params = json!({
        "taskId": task, "expectedCreated": first.created, "expectedCreatedMs": first.created_ms,
        "expectedTurn": 1, "expectedStartedSeq": first.started,
    });
    if let Some(key) = scheduled_key {
        params["scheduledTimeLimit"] = json!({ "idempotencyKey": wire_key(key) });
    }
    params
}

fn unverified() -> String {
    tr(
        "The scheduled turn could not be verified. Check the session. No new stop was sent.",
        "Le tour programmé n’a pas pu être vérifié. Vérifie la session. Aucun nouvel arrêt demandé.",
    ).to_owned()
}

fn asked(kernel: &dyn KernelCalls, method: &str, params: Value) -> Result<Value, String> {
    kernel.call(method, params)?
}

fn events(kernel: &dyn KernelCalls, task: &str, kinds: &[&str]) -> Result<Vec<Value>, String> {
    let read = asked(kernel, "harness_journal", json!({ "limit": PAGE, "taskId": task, "kinds": kinds }))?;
    let Value::Array(events) = read else { return Err(unverified()) };
    let mut previous = None;
    for event in &events {
        let seq = event["seq"].as_i64().filter(|n| *n > 0).ok_or_else(unverified)?;
        if event["taskId"] != task || previous.is_some_and(|p| p <= seq) || !event["kind"].as_str().is_some_and(|s| kinds.contains(&s)) {
            return Err(unverified());
        }
        previous = Some(seq);
    }
    if events.len() >= PAGE {
        return Err(unverified());
    }
    Ok(events)
}

/// Le coût du tour, seulement si chaque relevé a un prix ; sinon il reste inconnu.
fn cost(kernel: &dyn KernelCalls, task: &str, first: First, end: i64) -> Option<u64> {
    let reports = events(kernel, task, &["budget.usage"]).ok()?;
    let mut total = None;
    for report in reports {
        let seq = report["seq"].as_i64()?;
        if seq <= first.started || seq >= end {
            continue;
        }
        if report["turn"].as_u64() != Some(1) {
            return None;
        }
        let usd = report.pointer("/payload/added/usd").and_then(Value::as_f64).filter(|usd| usd.is_finite() && *usd >= 0.0)?;
        total = Some(total.unwrap_or(0.0) + usd);
    }
    total.map(|usd| (usd * 1_000_000.0).round() as u64)
}

/// Une tâche peut recevoir son premier message manuel après l'échec de sa consigne de départ.
/// La clé et le journal doivent tous deux attribuer le premier tour physique à cette consigne.
fn first_turn(kernel: &dyn KernelCalls, task: &str, key: &str, at_ms: i64) -> Result<Turn, String> {
    if task_id(key, at_ms) != task {
        return Err(unverified());
    }
    let admission = || asked(kernel, "harness_start_admission", json!({ "idempotencyKey": wire_key(key) }));
    let receipt = admission()?;
    if receipt["admitted"] != true || receipt["taskId"] != task {
        return Err(unverified());
    }
    match (receipt["state"].as_str(), receipt["turnStarted"].as_bool()) {
        (Some("starting"), Some(false)) => return Ok(Turn::Starting),
        (Some("failed" | "interrupted" | "deleted"), Some(false)) => return Ok(Turn::NotStarted),
        (Some("started"), Some(true)) => {}
        _ => return Err(unverified()),
    }
    let turn = journal_turn(kernel, task)?;
    // Une suppression peut rendre l'identifiant à une autre session pendant la lecture du
    // journal ou du coût. La clé originale, elle, dit alors « deleted ».
    let confirmed = admission()?;
    if ["admitted", "taskId", "admittedAtMs", "state", "turnStarted"].iter().any(|field| confirmed[*field] != receipt[*field]) {
        return Err(unverified());
    }
    Ok(turn)
}

fn journal_turn(kernel: &dyn KernelCalls, task: &str) -> Result<Turn, String> {
    let read = events(kernel, task, &[
        "task.created", "session.start_admitted", "session.start_no_turn", "task.reopened", "task.workers",
        "turn.started", "turn.finished", "turn.failed", "turn.interrupted",
    ])?;
    // Ordre chronologique jusqu'à la fin du premier tour. Une réouverture après cette fin
    // ne change pas le résultat et ne rattache ni carte ni coût de la conversation suivante.
    let mut history = read.iter().rev().filter(|e| e["kind"] != "task.workers" || e["payload"]["enabled"] != false);
    let created = history.next().filter(|e| {
        e["kind"] == "task.created" && e["turn"].is_null() && e["payload"].is_object() && e["payload"]["worker"].is_null()
    }).ok_or_else(unverified)?;
    let _admitted = history.next().filter(|e| {
        e["kind"] == "session.start_admitted" && e["turn"].is_null() && e["payload"].as_object().is_some_and(|p| p.is_empty())
    }).ok_or_else(unverified)?;
    let started = history.next().filter(|e| {
        e["kind"] == "turn.started" && e["turn"] == 1
            && e["payload"].as_object().is_some_and(|p| !p.contains_key("admissionId") && !p.contains_key("admissionPending"))
    }).ok_or_else(unverified)?;
    let first = First {
        created: created["seq"].as_i64().ok_or_else(unverified)?,
        created_ms: created["tsMs"].as_i64().filter(|n| *n > 0).ok_or_else(unverified)?,
        started: started["seq"].as_i64().ok_or_else(unverified)?,
    };
    let Some(mut end) = history.next() else { return Ok(Turn::Open(first)) };
    if end["turn"] != 1 || !matches!(end["kind"].as_str(), Some("turn.finished" | "turn.failed" | "turn.interrupted")) {
        return Err(unverified());
    }
    // L'interruption peut précéder le dernier relevé puis turn.failed.
    if end["kind"] == "turn.interrupted" {
        if let Some(failed) = history.next().filter(|e| e["kind"] == "turn.failed" && e["turn"] == 1) {
            end = failed;
        }
    }
    let (status, reason) = turn_result(end);
    let cost_micros = cost(kernel, task, first, end["seq"].as_i64().ok_or_else(unverified)?);
    Ok(Turn::Ended { first, status, reason, cost_micros })
}

/// Une décision sans numéro ne peut ni être rattachée au premier tour, ni être ignorée au
/// moment de l'arrêter. Une carte du tour suivant n'empêche pas de lire une fin déjà écrite.
fn waiting(snapshot: &Value, task: &str) -> (Vec<String>, bool) {
    let mut ids = Vec::new();
    let mut unassigned = false;
    for item in ["cards", "questions"]
        .iter()
        .filter_map(|list| snapshot.get(list)?.as_array())
        .flatten()
        .filter(|item| item["taskId"] == task)
    {
        if let Some(id) = item["id"].as_str().filter(|id| !id.is_empty() && item["turn"] == 1) {
            ids.push(id.to_owned());
        } else {
            unassigned = true;
        }
    }
    ids.sort();
    (ids, unassigned)
}

impl<C: Clock> Scheduler<UpstreamHost, C> {
    /// Un passage sur les exécutions en cours. Rend les erreurs, sans jamais inventer une fin :
    /// sans réponse du Kernel, l'exécution reste en cours et sera relue.
    pub fn follow(&mut self, follow: &mut Follow) -> Vec<String> {
        let mut errors = Vec::new();
        let running = self.running();
        follow.0.retain(|key, _| running.iter().any(|(_, k)| k == key));
        let Some(kernel) = self.host().kernel().cloned().filter(|_| !running.is_empty()) else { return errors };
        // Archiver le fil le masque dans la liste ordinaire sans arrêter son travail.
        let snapshot = match asked(kernel.as_ref(), "subscribe", json!({ "includeArchived": true })) {
            Ok(snapshot) if ["tasks", "cards", "questions"].iter().all(|list| snapshot[*list].is_array()) => snapshot,
            Ok(_) => return vec![unverified()],
            Err(e) => return vec![e],
        };
        for (rule, key) in running {
            let work = follow.0.entry(key.clone()).or_default();
            if let Err(e) = self.follow_one(kernel.as_ref(), &snapshot, work, &rule, &key) {
                errors.push(format!("{rule} · {e}"));
            }
        }
        errors
    }

    fn follow_one(&mut self, kernel: &dyn KernelCalls, snapshot: &Value, work: &mut Work, rule: &str, key: &str) -> Result<(), String> {
        let Some(occurrence) = self.registry().occurrence(key)? else { return Ok(()) };
        let Outcome::Admitted { receipt: task, pending } = &occurrence.outcome else { return Ok(()) };
        let mut tasks = snapshot["tasks"].as_array().into_iter().flatten().filter(|t| t["taskId"] == task.as_str());
        let state = tasks.next().map(|t| t["state"].as_str().ok_or_else(unverified)).transpose()?;
        if tasks.next().is_some() || !matches!(state, None | Some("starting" | "running" | "idle" | "closed" | "failed")) {
            return Err(unverified());
        }
        let live = matches!(state, Some("starting" | "running"));
        let now = self.now_ms();
        let (asked_now, unassigned) = waiting(snapshot, task);
        if live {
            work.silent = 0;
        }
        // Seul un intervalle de travail vérifié compte, hors préparation et attente de réponse.
        let working = state == Some("running") && asked_now.is_empty() && !unassigned;
        let step = work.seen_ms.take().filter(|_| working).map_or(0, |seen| now.saturating_sub(seen).clamp(0, STEP_MAX_MS));
        let elapsed = work.worked_ms.saturating_add(step);
        let minutes = self.rule(rule).and_then(|r| r.version(occurrence.revision).map(|v| self.limits().apply(&v.spec.limits).max_minutes));
        let over = minutes.is_some_and(|m| elapsed >= i64::from(m) * 60_000);
        // Une décision nouvelle ou la moindre demande d'arrêt exige une relecture immédiate.
        if live && !over && !work.stopped && !unassigned && asked_now == *pending
            && work.read_ms.is_some_and(|read| (0..REREAD_MS).contains(&now.saturating_sub(read)))
        {
            work.worked_ms = elapsed;
            work.seen_ms = working.then_some(now);
            return Ok(());
        }
        work.read_ms = None;
        let turn = first_turn(kernel, task, key, occurrence.at_ms).and_then(|turn| {
            let first = match turn {
                Turn::Open(first) | Turn::Ended { first, .. } => Some(first),
                _ => None,
            };
            // Une identité déjà vérifiée ne peut pas être remplacée sous ce même reçu.
            if work.first.is_some() && work.first != first {
                return Err(unverified());
            }
            work.first = first;
            Ok(turn)
        });
        let first = match turn {
            Ok(Turn::NotStarted) => return self.finish_because(rule, key, RunStatus::Failed, None, Vec::new(), Some(EndReason::NotStarted)),
            Ok(Turn::Ended { status, reason, cost_micros, .. }) => {
                // L’ancien Kernel n’indique pas le motif de la règle. Seul un arrêt accepté
                // et une fin interrompue en apportent alors la preuve. Sur un hôte récent,
                // le journal fait foi même si l’accusé n’est jamais arrivé.
                let (status, reason) = if !self.host().scheduled_time_limit && work.stopped && status == RunStatus::Cancelled {
                    (RunStatus::Failed, Some(EndReason::TimeLimit))
                } else {
                    (status, reason)
                };
                return self.finish_because(rule, key, status, cost_micros, asked_now, reason);
            }
            Ok(Turn::Open(first)) if live && !unassigned => first,
            Ok(Turn::Starting) if live => return Ok(()),
            other => {
                // Une clôture ou une coupure peut avoir emporté la preuve. Ne jamais en déduire
                // un succès ou un dépassement, ni laisser une session éteinte bloquer la règle.
                if !live {
                    work.silent = work.silent.saturating_add(1);
                    if work.silent >= SILENT_MAX {
                        self.finish_because(rule, key, RunStatus::Cancelled, None, Vec::new(), Some(EndReason::Interrupted))?;
                    }
                }
                return Err(other.err().unwrap_or_else(unverified));
            }
        };
        if asked_now != *pending {
            self.observe(rule, key, asked_now)?;
        }
        work.read_ms = Some(now);
        work.worked_ms = elapsed;
        work.seen_ms = working.then_some(now);
        if over && working && !work.stopped {
            let key = self.host().scheduled_time_limit.then_some(key);
            let reply = asked(kernel, "harness_stop_turn", stop_params(task, first, key))?;
            work.stopped = reply.as_bool().ok_or_else(|| tr(
                "The stop was not confirmed. Check the scheduled session.",
                "L’arrêt n’a pas été confirmé. Vérifie la session programmée.",
            ).to_owned())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_ins_279_la_fin_de_regle_exige_la_preuve_exacte_du_delai() {
        let limit = "turn stopped before its end: scheduled time limit reached";
        let failed = |error: &str| json!({"kind":"turn.failed", "payload":{"reason":"interrupted","error":error}});
        assert_eq!(turn_result(&failed(limit)), (RunStatus::Failed, Some(EndReason::TimeLimit)));
        assert_eq!(turn_result(&failed("turn stopped before its end: stopped by the user")), (RunStatus::Cancelled, Some(EndReason::StoppedByUser)));
        assert_eq!(turn_result(&failed(&format!("{limit} ?"))), (RunStatus::Cancelled, Some(EndReason::Interrupted)));
        let unconfirmed = json!({"kind":"turn.failed","payload":{"error":limit}});
        assert_eq!(turn_result(&unconfirmed), (RunStatus::Failed, None));
        let finished = json!({"kind":"turn.finished","payload":{"reason":"interrupted","error":limit}});
        assert_eq!(turn_result(&finished), (RunStatus::Succeeded, None));
    }

    #[test]
    fn dev_ins_279_un_message_libre_ne_suffit_pas_pour_conclure_a_un_arret_manuel() {
        let end = json!({"kind":"turn.failed","payload":{"error":"unexpected request: stopped by the user while preparing"}});
        assert_eq!(turn_result(&end), (RunStatus::Failed, None));
    }

    #[test]
    fn dev_ins_279_les_anciens_hotes_ne_recoivent_aucun_champ_supplementaire() {
        let first = First { created: 4, created_ms: 55, started: 8 };
        let mut expected = json!({"taskId":"t","expectedCreated":4,"expectedCreatedMs":55,"expectedTurn":1,"expectedStartedSeq":8});
        assert_eq!(stop_params("t", first, None), expected);
        expected["scheduledTimeLimit"] = json!({"idempotencyKey":"inser-rule:nuit/20261202T0230"});
        assert_eq!(stop_params("t", first, Some("nuit/20261202T0230")), expected);
    }
}
