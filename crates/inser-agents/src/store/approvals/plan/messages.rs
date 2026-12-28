//! Une décision sur un plan ou une réponse après arrêt ouvre un tour utilisateur.
//! Son texte seul ne suffit jamais à en changer la présentation.

use super::*;
use crate::compose::excerpts::digest;

const ANSWER: &str = "You were asking the operator a question when orcharness stopped. Here is the answer: go \
    on with the request it was for. It answers the question only: it approves nothing else.\n";

fn user_text(entry: &Entry) -> Option<&str> {
    let [Block::Text { text }] = &entry.content[..] else { return None };
    (entry.role == Role::User && entry.origin.is_none()).then_some(text)
}

/// Simple déclencheur d'une lecture du journal, y compris si le statut Running
/// a précédé le démarrage effectif du tour.
pub(super) fn to_check(entries: &[Entry]) -> bool {
    entries.iter().filter_map(user_text).any(|s| [PLAN_APPROVAL, PLAN_FEEDBACK, ANSWER].iter().any(|prefix| s.starts_with(prefix)))
}

fn admission(event: &JournalEvent) -> Option<&str> {
    event.payload.get("admissionId")?.as_str().filter(|s| !s.trim().is_empty())
}

/// Le journal peut couper une longue consigne mais conserve les identifiants.
/// On n'enregistre qu'une empreinte du plan, jamais une seconde copie par tour.
fn proof(events: &[JournalEvent], i: usize) -> Option<DecisionMessage> {
    let started = &events[i];
    let id = admission(started)?;
    let turn = started.turn.filter(|t| *t > 1)?;
    let mut matching = events.iter().filter(|e| {
        matches!(e.kind.as_str(), "turn.queued_by_user" | "turn.admission_failed" | "turn.started") && admission(e) == Some(id)
    });
    let queued = matching.next()?;
    if queued.kind != "turn.queued_by_user" || matching.next()?.seq != started.seq || matching.next().is_some() {
        return None;
    }
    let decision = queued.payload.get("decision")?.as_object()?;
    if decision.len() != 1 {
        return None;
    }
    let before = &events[..i];
    let source = before.iter().rev().find(|e| matches!(e.kind.as_str(),
        "turn.started" | "checkpoint.restore_started" | "checkpoint.restored" | "task.rebased" |
        "task.engine_changed" | "plan.proposed" | "question.asked"
    ))?;
    if source.seq >= queued.seq || source.turn != Some(turn - 1) {
        return None;
    }
    let subject = match source.kind.as_str() {
        "plan.proposed" => {
            let plan = ProposedPlan::from_event(source)?;
            if decision.get("plan")?.as_str()? != plan.plan_id {
                return None;
            }
            let kind = match queued.payload.get("permissionMode")?.as_str()? {
                "auto" => PlanDecisionKind::Approve,
                "plan" => PlanDecisionKind::KeepPlanning,
                _ => return None,
            };
            DecisionSubject::Plan { kind, bytes: plan.text.len(), digest: digest(&plan.text) }
        }
        "question.asked" => {
            let request: QuestionRequest = serde_json::from_value(source.payload.clone().into()).ok()?;
            if request.id.trim().is_empty() || decision.get("question")?.as_str()? != request.id
                || request.task_id != source.task_id || request.turn as i64 != turn - 1 || request.questions.is_empty()
            {
                return None;
            }
            DecisionSubject::Questions(request.questions.into_iter().map(|q| q.question).collect())
        }
        _ => return None,
    };
    let mut prompt = None;
    for event in [queued, started] {
        if let Some(value) = event.payload.get("consigne") {
            let text = value.as_str()?;
            if prompt.is_some_and(|seen| seen != text) {
                return None;
            }
            prompt = Some(text);
        }
    }
    Some(DecisionMessage { task_id: started.task_id.clone(), turn, subject, prompt: prompt.map(digest) })
}

pub(super) fn verified(events: &[JournalEvent]) -> DecisionMessages {
    if events.windows(2).any(|w| w[0].seq >= w[1].seq || w[0].task_id != w[1].task_id)
        || !events.iter().any(|e| e.kind == "turn.queued_by_user" && e.payload.contains_key("decision"))
    {
        return DecisionMessages::default();
    }
    let messages = events.iter().enumerate().filter(|(_, e)| e.kind == "turn.started")
        .filter_map(|(i, e)| Some((e.seq, proof(events, i)?))).collect();
    DecisionMessages(std::rc::Rc::new(messages))
}

fn answers(message: &str, questions: &[String]) -> Option<String> {
    let mut rest = message.strip_prefix(ANSWER)?;
    let mut rows = Vec::new();
    for (i, question) in questions.iter().enumerate() {
        let body = rest.strip_prefix(&format!("\nQuestion: {question}\nAnswer: "))?;
        let answer = if let Some(next) = questions.get(i + 1) {
            // Une balise dans la réponse appartient à la réponse. Si deux
            // découpages sont possibles, conserver le message intégral.
            let boundary = format!("\n\nQuestion: {next}\nAnswer: ");
            let at = body.find(&boundary)?;
            if body.rfind(&boundary) != Some(at) {
                return None;
            }
            rest = &body[at + 1..];
            &body[..at]
        } else {
            body
        };
        let label = tr("Answer", "Réponse");
        rows.push(format!("{question}\n\n{label} · {answer}"));
    }
    Some(rows.join("\n\n"))
}

impl DecisionMessages {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn display(&self, task_id: &str, entry: &Entry) -> Option<String> {
        let proof = self.0.get(&entry.seq)?;
        let text = user_text(entry)?;
        if proof.task_id != task_id || Some(proof.turn) != entry.turn || proof.prompt.as_ref().is_some_and(|p| *p != digest(text)) {
            return None;
        }
        match &proof.subject {
            DecisionSubject::Plan { kind, bytes, digest: expected } => {
                let plan = text.get(text.len().checked_sub(*bytes)?..)?;
                if digest(plan) != *expected {
                    return None;
                }
                match kind {
                    PlanDecisionKind::Approve => (text.strip_prefix(PLAN_APPROVAL)? == plan).then(|| tr("Plan approved", "Plan approuvé").into()),
                    PlanDecisionKind::KeepPlanning => {
                        // Le texte par défaut peut aussi être la note littérale de l'utilisateur.
                        let note = feedback(text, plan)?;
                        let label = tr("Continue planning", "Continuer à planifier");
                        Some(format!("{label}\n\n{note}"))
                    }
                }
            }
            DecisionSubject::Questions(questions) => answers(text, questions),
        }
    }
}
