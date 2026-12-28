//! Variante Bash sur place. L’hôte forme le résumé lui-même et confirme le
//! dossier de la source puis de la nouvelle session. Ni chemin, ni compte, ni
//! contenu de la réponse ne sont nécessaires à la relecture d’une demande.
use super::*;
use crate::compose::excerpts::digest;
use crate::review::folder::{local_folder_path, matches_creation};
use crate::review::terminals::LocalTerminal;
use crate::store::TaskMeta;

mod message;
pub(super) use message::Offer;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Scope {
    created: i64,
    created_ms: i64,
    identity: String,
    repo: String,
    account: String,
}

fn folder_changed() -> String {
    tr("The shared folder couldn’t be verified. Reopen the session before trying again.",
       "Le dossier partagé n’a pas pu être vérifié. Rouvre la session avant de réessayer.").into()
}

impl Scope {
    pub(super) async fn read(client: &HarnessClient, task: &TaskView) -> HarnessResult<Self> {
        let log = client.bash_journal(JournalCall {
            limit: 2, kind: Some("task.created".into()), task_id: Some(task.task_id.clone()), ..Default::default()
        }).await.map_err(|_| folder_changed())?;
        let [event] = log.as_slice() else { return Err(folder_changed()) };
        let reply = client.verified_session_folder(&task.task_id).await.map_err(|_| folder_changed())?;
        let account = task.account.as_deref().unwrap_or("cli");
        if !matches_creation(&task.task_id, &task.repo, event, &reply) || reply.folder != task.repo
            || event.payload.get("account").and_then(Value::as_str) != Some(account)
            || event.payload.get("engine").and_then(Value::as_str) != Some("claude-bash")
        {
            return Err(folder_changed());
        }
        Ok(Self {
            created: reply.created, created_ms: reply.created_ms, identity: reply.identity,
            repo: digest(&task.repo), account: digest(account),
        })
    }

    fn matches(&self, task: &TaskView) -> bool {
        task.engine == "claude-bash" && digest(&task.repo) == self.repo
            && digest(task.account.as_deref().unwrap_or("cli")) == self.account
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Shared {
    fork_id: String,
    anchor: i64,
    top: i64,
    scope: Scope,
    response_digest: String,
    /// Absent pour la variante depuis une réponse et dans les anciennes demandes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    edit: Option<message::Edit>,
}

impl Shared {
    pub(super) fn accepts(&self, step: &Step, r: &ConversationForkReceipt) -> bool {
        desktop_task(&self.fork_id) && self.fork_id != step.task_id && self.fork_id == r.task_id
            && self.edit.as_ref().is_none_or(|edit| edit.valid(self))
            && r.source == step.task_id && self.anchor > 0 && self.anchor == r.anchor_turn
            && r.source_top == self.top && self.top >= self.anchor && Some(r.source_revision) == step.revision
            && r.source_created == self.scope.created && r.source_created_ms == self.scope.created_ms
            && r.created > r.source_created && r.created_ms > 0 && !self.scope.identity.is_empty()
            && local_folder_path(&r.repo) && self.scope.repo == digest(&r.repo) && self.scope.account == digest(&r.account)
            && r.engine == "claude-bash" && r.conversation_history_revision == 0 && r.conversation == "recap"
    }

    async fn checked(&self, step: &Step, client: &HarnessClient, r: ConversationForkReceipt) -> HarnessResult<Answer> {
        if !self.accepts(step, &r) {
            return Err(mismatched_receipt());
        }
        let folder = client.verified_session_folder(&r.task_id).await.map_err(|_| folder_changed())?;
        if folder.task_id != r.task_id || folder.created != r.created || folder.created_ms != r.created_ms
            || folder.origin != r.repo || folder.folder != r.repo || folder.identity != self.scope.identity
        {
            return Err(folder_changed());
        }
        Ok(Answer::Shared(Box::new(r)))
    }

    pub(super) async fn send(&self, step: &Step, client: &HarnessClient) -> HarnessResult<Answer> {
        let call = ConversationFork {
            task_id: step.task_id.clone(), fork_id: self.fork_id.clone(), anchor_turn: self.anchor,
            expected_turn: self.top, expected_revision: step.revision.ok_or_else(conversation_changed)?,
            expected_created: self.scope.created, expected_created_ms: self.scope.created_ms,
            expected_folder_identity: self.scope.identity.clone(), response_digest: self.response_digest.clone(),
            files: SharedFiles::Shared, idempotency_key: step.key.clone(),
        };
        match client.fork_conversation(call).await? {
            ConversationForkResult::Done(receipt) => self.checked(step, client, receipt).await,
            ConversationForkResult::Refused(reason) => Ok(Answer::Refused(reason)),
            ConversationForkResult::Retired => Ok(Answer::Nothing(conversation_changed())),
            ConversationForkResult::None => Err(mismatched_receipt()),
        }
    }

    pub(super) async fn read(&self, step: &Step, client: &HarnessClient) -> HarnessResult<Kept> {
        match client.conversation_fork_receipt(&step.task_id, &self.fork_id, &step.key).await? {
            ConversationForkResult::Done(receipt) => self.checked(step, client, receipt).await.map(Kept::Known),
            ConversationForkResult::None | ConversationForkResult::Retired => Ok(Kept::Nothing),
            ConversationForkResult::Refused(_) => Err(mismatched_receipt()),
        }
    }
}

impl AgentsStore {
    /// La même garde que pour l’accès au dossier local, sans ouvrir de terminal.
    pub fn response_host(&self, cx: &App) -> bool {
        !self.is_bash() || LocalTerminal::offered(self, cx)
    }

    pub(super) fn shared_offered(&self, id: &str) -> bool {
        self.is_bash() && self.can_move_session(id) && desktop_task(id)
            && self.harness_offers(FORK_CONVERSATION_METHOD) && self.harness_offers(CONVERSATION_FORK_RECEIPT_METHOD)
            && self.conversation_revision(id).is_some() && self.released_copy(id).is_none()
            && self.tasks.get(id).is_some_and(|t| t.engine == "claude-bash" && local_folder_path(&t.repo)
                && t.isolation.is_none_or(|v| v == Isolation::Bash))
            && !self.meta.get(id).is_some_and(|m| m.placement == Some(Placement::Worktree))
            && !self.entries_of(id).iter().any(|e| e.role == Role::System
                && matches!(&e.content[..], [Block::Notice {kind, ..}] if kind == "conversation.forked"))
    }

    pub(super) fn shared_choice(&self, id: &str, state: &RewindState, target: &Target) -> Option<Shared> {
        let view = state.view.as_ref()?;
        let anchor = state.anchor()?;
        let top = *view.turns.last()?;
        let (scope, response_digest, edit) = if let Some(response) = &state.response {
            (response.bash.as_ref()?, digest(&target.text), None)
        } else {
            let offer = state.shared_edit.as_ref()?;
            if !offer.current(self, id) || anchor != offer.anchor || target.turn != offer.edit.turn
                || target.guides != self.guides_of(id, target.turn)
            {
                return None;
            }
            (&offer.scope, offer.response_digest.clone(), Some(offer.edit.clone()))
        };
        if !self.shared_offered(id) || state.files != TurnFiles::Keep || !state.untracked.is_empty()
            || view.files != [TurnFiles::Keep] || view.busy || view.revision != self.conversation_revision(id)
            || !scope.matches(self.tasks.get(id)?)
            || top < anchor || self.entries_of(id).iter().filter_map(|e| e.turn).max() != Some(top)
        {
            return None;
        }
        Some(Shared {
            fork_id: fresh_task_id(), anchor, top, scope: scope.clone(), response_digest, edit,
        })
    }

    /// Une relecture ne réouvre pas la session, ne remplace ni son titre ni ses
    /// propres réglages et ne réactive jamais une autorisation de la source.
    fn register_shared(&mut self, r: &ConversationForkReceipt, target: i64, after_response: bool) {
        let source = &r.source;
        let id = &r.task_id;
        if !self.tasks.contains_key(id) {
            self.tasks.insert(id.clone(), TaskView {
                task_id: id.clone(), repo: r.repo.clone(), instance: r.engine.clone(), engine: r.engine.clone(),
                account: Some(r.account.clone()), isolation: Some(Isolation::Bash), state: TaskState::Closed, error: None,
            });
            let choice = self.meta.get(source).cloned().unwrap_or_default().choice_for(&r.engine);
            self.meta.insert(id.clone(), TaskMeta {
                model: choice.model, effort: choice.effort, mode: Some(PermissionMode::Plan),
                placement: Some(Placement::Folder), fast: None, engine: Some(r.engine.clone()),
            });
            self.declare_conversation_revision(id, r.conversation_history_revision);
        }
        if self.catalog.get(id).is_none_or(|entry| entry.title.is_none()) {
            let title = if after_response {
                tr_format!("Conversation after response {target}", "Conversation après la réponse {target}")
            } else {
                tr_format!("Conversation from message {target}", "Conversation depuis le message {target}")
            };
            self.catalog = crate::catalog::set_title(&self.catalog, id, Some(&title));
        }
    }

    pub(super) fn adopt_shared(&mut self, r: ConversationForkReceipt, open: bool, cx: &mut Context<Self>) {
        let target = r.anchor_turn;
        self.register_shared(&r, target, true);
        let source = r.source;
        let id = r.task_id;
        let outcome = Outcome::Branched {
            source: source.clone(), task_id: id.clone(), target, after_response: true, left_out: vec![], guides: vec![],
        };
        *self.rewind_mut(if open { &id } else { &source }) = RewindState {
            outcome: Some(outcome), opened: open, ..RewindState::default()
        };
        if open {
            self.rt.history.rewinds.remove(&source);
            self.open_session(&id, false, cx);
        }
        self.load_transcript(&id, false, cx).detach();
        self.changed(cx);
    }
}
