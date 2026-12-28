//! Questions interactives d'Orcharness. La demande appartient au tour et au lien
//! qui l'a ouverte. Le choix du mode d'autorisation ne la résout jamais.

use futures::FutureExt;
use inser_core::i18n::tr;
use inser_core::tr_format;

use super::*;
use crate::thread::goal_words::session_refusal;

mod draft;
pub use draft::QuestionDraft;

#[cfg(all(test, target_os = "macos"))]
mod tests;

/// Pourquoi la réponse n'est pas partie, dans la langue de la fenêtre.
fn question_refusal(error: &str) -> String {
    if error.contains("already handled or unknown") || error.contains("already used for another request") {
        return tr("This question is no longer waiting for an answer.", "Cette question n’attend plus de réponse.").into();
    }
    match session_refusal(error) {
        Some(said) => said.into(),
        None => tr_format!("Answer unconfirmed. {error}", "Réponse non confirmée. {error}"),
    }
}

impl AgentsStore {
    pub fn question_for(&self, task_id: &str) -> Option<&QuestionRequest> {
        self.questions.values().find(|q| q.task_id == task_id)
    }

    pub fn answering_question(&self, question_id: &str) -> bool {
        self.rt.answering_questions.contains(question_id)
    }

    pub fn question_error(&self, question_id: &str) -> Option<&str> {
        self.rt.question_errors.get(question_id).map(String::as_str)
    }

    pub(super) fn clear_questions(&mut self) {
        self.rt.question_reads.clear();
        self.questions.clear();
        self.rt.answering_questions.clear();
        self.rt.question_errors.clear();
    }

    pub(super) fn drop_questions(&mut self, task_id: &str) {
        self.rt.question_reads.remove(task_id);
        self.questions.retain(|id, question| {
            if question.task_id != task_id {
                return true;
            }
            self.rt.answering_questions.remove(id);
            self.rt.question_errors.remove(id);
            false
        });
    }

    pub(super) fn close_question(&mut self, task_id: &str, question_id: &str, cx: &mut App) {
        // La clôture peut arriver avant que la première lecture ait affiché la carte.
        self.rt.question_reads.remove(task_id);
        if let Some(request) = self.questions.get(question_id).filter(|q| q.task_id == task_id) {
            self.forget_question_draft(task_id, Some(request), cx);
            self.questions.shift_remove(question_id);
            self.rt.answering_questions.remove(question_id);
            self.rt.question_errors.remove(question_id);
        }
    }

    /// La question qu'un arrêt a laissée sans réponse : relue quand on ouvre une session fermée,
    /// montrée comme les autres. La réponse rouvre la session ; aucune ne donne une autorisation.
    pub(super) fn refresh_left_question(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        if !self.left_question_readable() || !self.session_closed(task_id) {
            return Task::ready(());
        }
        let generation = self.rt.generation;
        self.rt.next_question_read += 1;
        let ticket = self.rt.next_question_read;
        self.rt.question_reads.insert(task_id.to_owned(), ticket);
        let previous = self.question_for(task_id).cloned();
        let client = Self::client(cx);
        let read = client.question_left(TaskCall::new(task_id));
        let task_id = task_id.to_owned();
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |s, cx| {
                if s.rt.generation != generation || s.rt.question_reads.get(&task_id) != Some(&ticket) {
                    return;
                }
                s.rt.question_reads.remove(&task_id);
                if current_harness_client(cx).is_none_or(|current| !client.same(&current)) || !s.left_question_readable()
                    || !s.session_closed(&task_id) || s.question_for(&task_id) != previous.as_ref()
                {
                    return;
                }
                let left = match result {
                    Ok(left) if left.as_ref().is_none_or(|q| q.task_id == task_id && !q.id.is_empty()
                        && !q.questions.is_empty() && s.questions.get(&q.id).is_none_or(|old| old.task_id == task_id)) => left,
                    // Une projection ne peut certifier une absence en cas d'erreur.
                    // Après connexion, laisser en place une question déjà affichée.
                    _ => {
                        if s.reading_service() {
                            s.lose(tr("Incomplete question data. Reconnect.", "Question incomplète. Reconnecte-toi.").into(), None, cx);
                        }
                        return;
                    }
                };
                if s.question_for(&task_id) == left.as_ref() {
                    return;
                }
                if let Some(previous) = &previous {
                    s.forget_question_draft(&task_id, Some(previous), cx);
                }
                s.drop_questions(&task_id);
                if let Some(question) = left {
                    s.questions.insert(question.id.clone(), question);
                }
                s.changed_volatile(cx);
            });
        });
        if self.reading_service() {
            let read = task.shared();
            self.rt.pending_reads.push(read.clone());
            cx.spawn(async move |_, _| read.await)
        } else {
            task
        }
    }

    /// Une réponse en vol exclut un second envoi. Le harness clôt lui-même la demande
    /// (`questionClosed`), parfois avant que la réponse à l'appel arrive.
    pub fn answer_question(&mut self, question_id: &str, answers: QuestionAnswers, cx: &mut Context<Self>) -> Task<()> {
        if self.read_only_service().is_some() {
            return Task::ready(());
        }
        let Some(question) = self.questions.get(question_id) else { return Task::ready(()) };
        if self.answering_question(question_id) {
            return Task::ready(());
        }
        let question = question.clone();
        let (id, task_id) = (question_id.to_owned(), question.task_id.clone());
        if let Err(reason) = question.validate_answers(&answers) {
            self.rt.question_errors.insert(id, reason);
            self.changed_volatile(cx);
            return Task::ready(());
        }
        self.rt.question_errors.remove(&id);
        self.rt.answering_questions.insert(id.clone());
        self.changed_volatile(cx);
        let generation = self.rt.generation;
        let left = self.session_closed(&task_id);
        let offered = self.dormant_decisions_offered();
        let call = Self::client(cx).answer_question(AnswerQuestion {
            question_id: id.clone(),
            answers,
            task_id: offered.then(|| task_id.clone()),
            attended: offered.then_some(true),
        });
        cx.spawn(async move |this, cx| {
            let answered = call.await;
            let _ = this.update(cx, |s, cx| {
                if s.rt.generation != generation {
                    return;
                }
                match answered {
                    Ok(()) => {
                        // Une reprise peut avoir déjà retiré la carte avant le reçu.
                        // Un autre libellé sous le même identifiant reste indépendant.
                        if left && s.questions.get(&id) == Some(&question) {
                            s.close_question(&task_id, &id, cx);
                            s.changed(cx);
                        } else {
                            s.forget_question_draft(&task_id, Some(&question), cx);
                        }
                    }
                    Err(error) => {
                        if s.rt.answering_questions.remove(&id) {
                            s.rt.question_errors.insert(id, question_refusal(&error));
                            s.changed_volatile(cx);
                        }
                        s.refresh_left_question(&task_id, cx).detach();
                    }
                }
            });
        })
    }
}
