//! Questions interactives d'Orcharness. La demande appartient au tour et au lien
//! qui l'a ouverte. Le choix du mode d'autorisation ne la résout jamais.

use inser_core::tr_format;

use super::*;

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
        self.questions.clear();
        self.rt.answering_questions.clear();
        self.rt.question_errors.clear();
    }

    pub(super) fn drop_questions(&mut self, task_id: &str) {
        self.questions.retain(|id, question| {
            if question.task_id != task_id {
                return true;
            }
            self.rt.answering_questions.remove(id);
            self.rt.question_errors.remove(id);
            false
        });
    }

    pub(super) fn close_question(&mut self, task_id: &str, question_id: &str) {
        if self.questions.get(question_id).is_some_and(|q| q.task_id == task_id) {
            self.questions.shift_remove(question_id);
            self.rt.answering_questions.remove(question_id);
            self.rt.question_errors.remove(question_id);
        }
    }

    /// Une réponse en vol exclut un second envoi. Le harness clôt lui-même la demande
    /// (`questionClosed`), parfois avant que la réponse à l'appel arrive.
    pub fn answer_question(&mut self, question_id: &str, answers: QuestionAnswers, cx: &mut Context<Self>) -> Task<()> {
        let Some(question) = self.questions.get(question_id) else { return Task::ready(()) };
        if self.answering_question(question_id) {
            return Task::ready(());
        }
        let id = question_id.to_owned();
        if let Err(reason) = question.validate_answers(&answers) {
            self.rt.question_errors.insert(id, reason);
            self.changed_volatile(cx);
            return Task::ready(());
        }
        self.rt.question_errors.remove(&id);
        self.rt.answering_questions.insert(id.clone());
        self.changed_volatile(cx);
        let generation = self.rt.generation;
        let call = Self::client(cx).answer_question(AnswerQuestion { question_id: id.clone(), answers });
        cx.spawn(async move |this, cx| {
            if let Err(error) = call.await {
                let _ = this.update(cx, |s, cx| {
                    if s.rt.generation == generation && s.rt.answering_questions.remove(&id) {
                        s.rt.question_errors.insert(id, tr_format!("Answer unconfirmed. {error}", "Réponse non confirmée. {error}"));
                        s.changed_volatile(cx);
                    }
                });
            }
        })
    }
}
