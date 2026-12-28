//! Une variante depuis un message a deux repères distincts. L’hôte conserve
//! la réponse du tour précédent. Seul Inser rend le message suivant au champ.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Edit {
    pub(super) turn: i64,
    seq: i64,
    digest: String,
}

impl Edit {
    pub(super) fn valid(&self, fork: &Shared) -> bool {
        self.turn > fork.anchor && self.turn <= fork.top && self.seq > fork.scope.created
            && self.digest.len() == 64 && self.digest.bytes().all(|c| c.is_ascii_hexdigit())
    }
}

/// Les identités locales du choix expirent à la reconnexion ou à la relecture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::store::history::rewind) struct Offer {
    pub(super) scope: Scope,
    pub(super) anchor: i64,
    pub(super) response_digest: String,
    pub(super) edit: Edit,
    wire_digest: String,
    epoch: u64,
    transcript: i64,
    entries: usize,
    revision: u64,
}

pub(in crate::store::history::rewind) struct Candidate {
    task: TaskView,
    anchor: i64,
    response_digest: String,
    target: Target,
    wire: String,
    epoch: u64,
    transcript: i64,
    entries: usize,
    revision: u64,
}

fn preceding(view: &TurnHistoryView, turn: i64) -> Option<i64> {
    if view.busy || view.files != [TurnFiles::Keep] || view.turns.first().is_none_or(|t| *t <= 0)
        || !view.turns.windows(2).all(|p| p[0] < p[1])
    {
        return None;
    }
    let at = view.turns.iter().position(|t| *t == turn)?;
    view.turns.get(at.checked_sub(1)?).copied()
}

/// La frontière s’applique même si le premier message de la nouvelle conversation
/// a depuis été annulé. Seul le journal contient aussi les tours devenus invisibles.
fn admission(id: &str, anchor: i64, target: &Target, wire: &str, starts: &[JournalEvent]) -> Option<(Edit, usize)> {
    let mut anchor_seq = None;
    let mut found = None;
    for start in starts {
        let turn = start.turn?;
        if start.kind != "turn.started" || start.task_id != id || start.seq <= 0 || turn <= 0
            || turn > anchor && start.payload.contains_key("freshContext")
        {
            return None;
        }
        if turn == anchor && anchor_seq.replace(start.seq).is_some() {
            return None;
        }
        if turn == target.turn && found.replace(start).is_some() {
            return None;
        }
    }
    let start = found?;
    if anchor_seq? >= start.seq || start.payload.get("consigne")?.as_str()? != wire {
        return None;
    }
    let count = match (start.payload.get("editorPrompt"), start.payload.get("editorAttachments")) {
        (None, None) if wire == target.text => 0,
        (Some(Value::String(text)), Some(Value::Array(files))) if text == &target.text && !files.is_empty() => {
            let (prompt, sent) = split_attachments(wire);
            if prompt != *text || sent.len() != files.len() { return None }
            files.len()
        }
        _ => return None,
    };
    let digest = digest(&serde_json::json!([id, target.turn, start.seq, start.ts_ms, wire,
        target.text, target.guides, start.payload.get("editorAttachments")]).to_string());
    Some((Edit { turn: target.turn, seq: start.seq, digest }, count))
}

fn prompt(entries: &[Entry], turn: i64) -> Option<&str> {
    let entry = entries.iter().find(|e| e.turn == Some(turn) && e.role == Role::User)?;
    let [block] = entry.content.as_slice() else { return None };
    block.message_text().filter(|text| !text.trim().is_empty())
}

impl Candidate {
    pub(in crate::store::history::rewind) async fn verify(self, client: &HarnessClient, view: &TurnHistoryView) -> Option<Offer> {
        if view.revision != Some(self.revision) || preceding(view, self.target.turn)? != self.anchor {
            return None;
        }
        let scope = Scope::read(client, &self.task).await.ok()?;
        let id = &self.task.task_id;
        // À chaque révision, un tour au plus a disparu du transcript.
        // Quand le journal est plus long, ne demander que le suffixe utile.
        let visible = view.turns.last()?.checked_sub(self.anchor)?.checked_add(1)?;
        let limit = u32::try_from(visible).ok()?.saturating_add(u32::try_from(self.revision).ok()?).min(2000);
        let starts = client.bash_journal(JournalCall {
            limit, kind: Some("turn.started".into()), task_id: Some(id.clone()), ..Default::default()
        }).await.ok()?;
        let (edit, _) = admission(id, self.anchor, &self.target, &self.wire, &starts)?;
        Some(Offer {
            scope, anchor: self.anchor, response_digest: self.response_digest, edit, wire_digest: digest(&self.wire),
            epoch: self.epoch, transcript: self.transcript, entries: self.entries, revision: self.revision,
        })
    }
}

impl Offer {
    fn same_session(&self, s: &AgentsStore, id: &str) -> bool {
        s.shared_offered(id) && self.epoch == s.epoch && self.transcript == s.transcript_revision(id)
            && self.entries == s.entries_of(id).len() && Some(self.revision) == s.conversation_revision(id)
            && s.tasks.get(id).is_some_and(|task| self.scope.matches(task))
    }

    /// Vérifier les textes à l’ouverture puis au clic, sans recalculer leur
    /// empreinte à chaque image tant que la génération du fil n’a pas changé.
    pub(in crate::store::history::rewind) fn current(&self, s: &AgentsStore, id: &str) -> bool {
        self.same_session(s, id)
            && prompt(s.entries_of(id), self.edit.turn).is_some_and(|wire| digest(wire) == self.wire_digest)
            && s.reply_before(id, self.edit.turn).is_some_and(|(turn, reply)| {
                turn == self.anchor && digest(reply) == self.response_digest
            })
    }
}

impl Shared {
    pub(in crate::store::history::rewind) fn message_turn(&self) -> Option<i64> {
        self.edit.as_ref().map(|edit| edit.turn)
    }

    pub(in crate::store::history::rewind) fn destination(&self) -> &str {
        &self.fork_id
    }

    /// Retrouve la consigne à partir de son admission. La demande privée ne
    /// contient ni le texte, ni les chemins ou les octets des pièces.
    pub(in crate::store::history::rewind) async fn message_after_fork(
        &self, step: &Step, client: &HarnessClient, selected: Option<Target>,
    ) -> HarnessResult<Option<Target>> {
        let Some(edit) = &self.edit else { return Ok(None) };
        let history = |id: &str| client.conversation_history(TurnHistoryRead {
            task_id: id.into(), idempotency_key: None, preview: false,
        });
        let source = &step.task_id;
        let folder = client.verified_session_folder(source).await?;
        if folder.task_id != *source || folder.created != self.scope.created || folder.created_ms != self.scope.created_ms
            || folder.origin != folder.folder || self.scope.repo != digest(&folder.folder) || self.scope.identity != folder.identity
        {
            return Ok(None);
        }
        let view = history(source).await?;
        if view.revision != step.revision || preceding(&view, edit.turn) != Some(self.anchor)
            || view.turns.last() != Some(&self.top)
        {
            return Ok(None);
        }
        let target = if let Some(selected) = selected {
            selected
        } else {
            // Après une coupure, reconstituer le choix à l’identique. À chaud,
            // le texte vérifié avant l’appel est encore dans le panneau.
            let (entries, starts, origin) = client.bash_transcript_and_starts(source).await?;
            if origin.is_some() || starts.is_empty() { return Err(conversation_changed()) }
            let Some(wire) = prompt(&entries, edit.turn) else { return Ok(None) };
            let target = Target {
                turn: edit.turn, text: split_attachments(wire).0,
                guides: said_in(&entries, edit.turn).into_iter().skip(1).collect(), later_guides: 0,
            };
            if !admission(source, self.anchor, &target, wire, &starts)
                .is_some_and(|(proof, count)| proof == *edit && count == step.attachment_count)
            {
                return Ok(None);
            }
            target
        };
        let child = history(&self.fork_id).await?;
        Ok(unused(&child).then_some(target))
    }
}

fn unused(view: &TurnHistoryView) -> bool {
    !view.busy && view.revision == Some(0) && view.files == [TurnFiles::Keep]
        && view.turns.is_empty() && view.undo.is_none() && view.redo.is_none()
}

impl AgentsStore {
    fn shared_idle(&self, id: &str) -> bool {
        !self.fresh_context_armed(id) && !self.deleting.contains(id) && self.rt.queue_loaded
            && !self.queues.get(id).is_some_and(|q| !q.items.is_empty() || q.relay_pause.is_some())
            && !self.switching_harness() && !self.rt.transcript_resets.contains_key(id)
    }

    fn reply_before<'a>(&'a self, id: &str, turn: i64) -> Option<(i64, &'a str)> {
        let entries = self.entries_of(id);
        let at = entries.iter().position(|e| e.turn == Some(turn))?;
        let entry = entries[..at].last()?;
        let [block] = entry.content.as_slice() else { return None };
        let (anchor, reply) = self.response_in(id, &format!("{}:0", entry.seq), entry.ts_ms, block.message_text()?)?;
        (anchor < turn).then_some((anchor, reply))
    }

    pub(in crate::store::history::rewind) fn prepare_shared_edit(&mut self, id: &str, cx: &mut Context<Self>) -> Option<Candidate> {
        let state = self.rewind(id)?;
        if state.phase != RewindPhase::Reading || state.after_response() || !self.shared_offered(id) || !self.response_host(cx) {
            return None;
        }
        let target = state.target.clone()?;
        let (anchor, reply) = self.reply_before(id, target.turn)?;
        let response_digest = digest(reply);
        self.load_queue(cx);
        self.load_fresh_contexts(cx).ok()?;
        if !self.shared_idle(id) { return None }
        Some(Candidate {
            task: self.tasks.get(id)?.clone(), anchor, response_digest, wire: prompt(self.entries_of(id), target.turn)?.to_owned(),
            target, epoch: self.epoch, transcript: self.transcript_revision(id),
            entries: self.entries_of(id).len(), revision: self.conversation_revision(id)?,
        })
    }

    pub fn shared_edit_offered(&self, id: &str, cx: &App) -> bool {
        self.rewind(id).is_some_and(|state| {
            state.phase == RewindPhase::Choosing && state.shared_edit.as_ref().is_some_and(|offer| offer.same_session(self, id))
                && matches!(state.attachments, Attachments::Verified { .. } | Attachments::None)
                && self.response_host(cx) && self.shared_idle(id)
        })
    }

    pub(in crate::store::history::rewind) fn shared_branch_guides(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.conversation_revision(id) != Some(0) || self.rt.history.rewinds.contains_key(id) {
            return;
        }
        let [entry] = self.entries_of(id) else { return };
        let [Block::Notice { kind, text }] = entry.content.as_slice() else { return };
        if entry.role != Role::System || entry.turn != Some(0) || kind != "conversation.forked" {
            return;
        }
        let drafts = DraftsStore::global(cx);
        let Some(saved) = drafts.read(cx).returned_message(id).filter(|m| {
            m.profile == self.draft_profile() && !m.added && !m.guides.is_empty()
                && m.operation.starts_with("conversation-variant-")
                && m.operation.ends_with(&format!("-{}-{text}", entry.ts_ms))
        }) else { return };
        let draft = drafts.read(cx).draft(id);
        let prefix = saved.inserted.then(|| draft.text.get(..saved.prefix_len)).flatten().map(str::to_owned);
        *self.rewind_mut(id) = RewindState {
            outcome: Some(Outcome::BranchGuides { turn: saved.turn, guides: saved.guides.clone() }),
            inserted: prefix, ..RewindState::default()
        };
        self.changed(cx);
    }

    pub(in crate::store::history::rewind) fn adopt_shared_message(
        &mut self, step: &Step, turn: i64, receipt: ConversationForkReceipt, open: bool, cx: &mut Context<Self>,
    ) -> bool {
        let id = &receipt.task_id;
        let source = &step.task_id;
        let state = self.rewind_mut(source);
        let message = state.target.take().filter(|target| target.turn == turn);
        let mut files = std::mem::take(&mut state.attachments);
        self.register_shared(&receipt, turn, false);
        self.load_queue(cx);
        let drafts = DraftsStore::global(cx);
        let profile = self.draft_profile();
        let operation = format!("{}-{}-{}", step.key, receipt.created_ms, receipt.anchor_turn);
        let recovered = drafts.update(cx, |d, cx| d.recover_for_rewind(id, cx));
        if !recovered || self.load_fresh_contexts(cx).is_err() || !self.rt.queue_loaded {
            return false;
        }
        let same = drafts.read(cx).returned_message(id).is_some_and(|m| {
            m.operation == operation && m.profile == profile && m.turn == turn
        });
        let available = self.shared_idle(id) && self.conversation_revision(id) == Some(0)
            && self.tasks.get(id).is_some_and(|task| task.state == TaskState::Closed && task.repo == receipt.repo
                && task.engine == receipt.engine && task.account.as_deref().unwrap_or("cli") == receipt.account)
            && !self.entries_of(id).iter().any(|e| e.turn.is_some_and(|t| t > 0))
            && !self.echoes.contains_key(id) && !self.rt.starting.contains(id)
            && (same || (!drafts.read(cx).occupied(id) && drafts.read(cx).correction_id(id).is_none()
                && drafts.read(cx).returned_message(id).is_none()))
            && (step.attachment_count == 0 || matches!(&files, Attachments::Verified { turn: t, .. } if *t == turn));
        let message = message.filter(|_| available);
        let mut guides = vec![];
        let mut inserted = None;
        let mut review_text = false;
        if let Some(target) = &message {
            let returned = ReturnedMessage {
                profile, turn, operation, inserted: false, prefix_len: 0, guides: target.guides.clone(),
                added: false, files: vec![], cards: None,
            };
            let result = put_message(id, &target.text, returned, &mut files, cx);
            if !result.saved { return false }
            if let Some(saved) = drafts.read(cx).returned_message(id) {
                inserted = returned_prefix(saved, &target.text);
                if !saved.added { guides = saved.guides.clone(); }
            }
            review_text = Self::review_blocks(&target.text);
        } else {
            files = Attachments::None;
        }
        let open = open && message.is_some() && self.view == crate::store::View::Sessions
            && self.panes.get(self.active_pane()) == Some(source);
        let outcome = Outcome::Branched {
            source: source.clone(), task_id: id.clone(), target: turn, after_response: false, left_out: vec![], guides,
        };
        *self.rewind_mut(if open { id } else { source }) = RewindState {
            outcome: Some(outcome), opened: open, inserted, attachments: files, review_text, draft_skipped: message.is_none(),
            ..RewindState::default()
        };
        if open {
            self.rt.history.rewinds.remove(source);
            self.open_session(id, false, cx);
        } else if message.is_some() {
            self.shared_branch_guides(id, cx);
        }
        self.load_transcript(id, false, cx).detach();
        self.changed(cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::storage::{LocalStore, set_local_store};
    use crate::persist::{Storage, set_storage};
    use crate::store::TaskLog;
    use gpui_kit::{AppContext as _, TestAppContext};
    use serde_json::json;

    const SOURCE: &str = "desk-source";
    const CHILD: &str = "desk-enfant";

    fn start(seq: i64, turn: i64, body: &str) -> JournalEvent {
        serde_json::from_value(json!({
            "taskId":SOURCE, "turn":turn, "seq":seq, "tsMs":seq*10, "kind":"turn.started",
            "payload":{"consigne":body},
        })).unwrap()
    }

    fn target() -> Target {
        Target { turn: 10, text: "MANGUE".into(), guides: vec!["En français.".into()], later_guides: 0 }
    }

    fn view() -> TurnHistoryView {
        TurnHistoryView {
            revision: Some(2), busy: false, turns: vec![1, 8, 10, 11],
            undo: Some(TurnRef { turn: 11, prompt: "Onze.".into() }),
            redo: None, files: vec![TurnFiles::Keep], receipt: None, preview: None,
        }
    }

    #[test]
    fn dev_ins_236_seule_la_derniere_reponse_avant_ce_message_compte() {
        let v = view();
        assert_eq!(preceding(&v, 10), Some(8));
        assert_eq!(preceding(&v, 9), None);
        assert_eq!(preceding(&v, 1), None);
        for turns in [vec![8, 10, 10], vec![8, 10, 7], vec![0, 10]] {
            assert_eq!(preceding(&TurnHistoryView { turns, ..view() }, 10), None);
        }
        let clear = |mut e: JournalEvent| {
            e.payload.insert("freshContext".into(), json!(true));
            e
        };
        let a = start(80, 8, "Huit");
        let b = start(100, 10, "MANGUE");
        let log = [b.clone(), clear(a.clone())];
        let proof = |starts: &[JournalEvent]| admission(SOURCE, 8, &target(), "MANGUE", starts);
        let (edit, count) = proof(&log).unwrap();
        assert_eq!(count, 0);
        assert_eq!(edit.seq, 100);
        assert_ne!(edit, proof(&[start(101, 10, "MANGUE"), a.clone()]).unwrap().0);
        let mut foreign = b.clone();
        foreign.task_id = CHILD.into();
        let mut guide = target();
        guide.guides[0].push('!');
        assert_ne!(edit, admission(SOURCE, 8, &guide, "MANGUE", &log).unwrap().0);
        for invalid in [
            vec![b.clone()],
            vec![b.clone(), b.clone(), a.clone()],
            vec![b.clone(), clear(start(90, 9, "Invisible")), a.clone()],
            vec![clear(start(120, 12, "Après")), b.clone(), a.clone()],
            vec![clear(b.clone()), a.clone()],
            vec![b.clone(), start(102, 8, "Huit")],
            vec![foreign, a.clone()],
            vec![start(100, 10, "MANGUE "), a],
        ] {
            assert!(proof(&invalid).is_none());
        }
    }

    #[test]
    fn dev_ins_236_les_pieces_exigent_toutes_les_preuves_du_message() {
        let wire = "MANGUE\n\nFiles attached by the user, in the task folder:\n- .orcharness-attachments/origine/test.txt";
        let a = start(80, 8, "Huit");
        let mut b = start(100, 10, wire);
        let proof = |e| admission(SOURCE, 8, &target(), wire, &[e, a.clone()]);
        assert!(proof(b.clone()).is_none());
        b.payload.insert("editorPrompt".into(), json!("MANGUE"));
        assert!(proof(b.clone()).is_none());
        b.payload.insert("editorAttachments".into(), json!([{"name":"test.txt"}]));
        assert_eq!(proof(b.clone()).unwrap().1, 1);
        b.payload.insert("editorPrompt".into(), json!("Autre"));
        assert!(proof(b.clone()).is_none());
        b.payload.insert("editorPrompt".into(), json!("MANGUE"));
        b.payload.insert("editorAttachments".into(), json!([]));
        assert!(proof(b).is_none());
    }

    #[test]
    fn dev_ins_236_le_recu_ne_suffit_pas_si_la_conversation_a_servi() {
        let empty = TurnHistoryView { turns: vec![], revision: Some(0), undo: None, ..view() };
        assert!(unused(&empty));
        for busy in [
            TurnHistoryView { revision: Some(1), ..empty.clone() },
            TurnHistoryView { turns: vec![1], ..empty.clone() },
            TurnHistoryView { busy: true, ..empty.clone() },
            TurnHistoryView { files: vec![], ..empty.clone() },
            TurnHistoryView { redo: view().undo, ..empty.clone() },
            TurnHistoryView { undo: view().undo, ..empty },
        ] {
            assert!(!unused(&busy));
        }
    }

    #[gpui_kit::test]
    fn dev_ins_236_reprendre_le_brouillon_une_fois_sans_lancer_ni_ecraser(cx: &mut TestAppContext) {
        cx.update(|cx| {
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            let store = cx.new(|_| AgentsStore::empty());
            store.update(cx, |s, cx| {
                s.connected = true;
                s.link = HarnessLink::Ready;
                s.bash = true;
                s.rpc_protocol = Some(4);
                s.session_protocols = serde_json::from_value(json!({
                    "conversationHistoryProtocol":1,
                    "conversationHistoryEngines":[{"engine":"claude-bash","conversation":"recap"}],
                    "verifiedSessionFolderProtocol":1,"conversationForkProtocol":1
                })).unwrap();
                s.tasks.insert(SOURCE.into(), TaskView {
                    task_id: SOURCE.into(), engine: "claude-bash".into(), instance: "claude-bash".into(),
                    repo: "/test/source".into(), state: TaskState::Closed, account: Some("cli".into()),
                    isolation: Some(Isolation::Bash), error: None,
                });
                s.panes = vec![SOURCE.into()];
                s.declare_conversation_revision(SOURCE, 2);
                let entry = |seq, turn, role, content| Entry {
                    v: 1, seq, ts_ms: seq, turn: Some(turn), role, message: None, content: vec![content], origin: None,
                };
                let log = TaskLog {
                    loaded: true, delta: None,
                    entries: vec![
                        entry(1, 1, Role::User, Block::text("Un")),
                        entry(2, 8, Role::User, Block::text("Mémorise.")),
                        entry(3, 8, Role::Assistant, Block::text("Huit")),
                        entry(4, 10, Role::User, Block::text("MANGUE")),
                        entry(5, 10, Role::User, Block::text("En français.")),
                        entry(6, 11, Role::User, Block::text("Onze.")),
                    ],
                };
                s.logs.insert(SOURCE.into(), log.clone());
                let offer = Offer {
                    scope: Scope { created:20, created_ms:33, identity:"4-8-12".into(),
                        repo:digest("/test/source"), account:digest("cli") },
                    anchor:8, response_digest:digest("Huit"), wire_digest:digest("MANGUE"),
                    edit:Edit { turn:10, seq:100, digest:digest("Dix") },
                    epoch:s.epoch, transcript:s.transcript_revision(SOURCE), entries:log.entries.len(), revision:2,
                };
                let state = RewindState {
                    view:Some(view()), target:Some(target()), shared_edit:Some(offer.clone()), route:Route::Apart,
                    ..RewindState::default()
                };
                let choice = s.shared_choice(SOURCE, &state, &target()).unwrap();
                assert_eq!(choice.anchor, 8);
                assert_eq!(choice.response_digest, digest("Huit"));
                assert_eq!(choice.message_turn(), Some(10));
                for (i, body) in [(2, "Autre réponse"), (3, "Autre texte")] {
                    let mut changed = log.clone();
                    changed.entries[i].content = vec![Block::text(body)];
                    s.logs.insert(SOURCE.into(), changed);
                    assert!(s.shared_choice(SOURCE, &state, &target()).is_none());
                }
                s.logs.insert(SOURCE.into(), log);
                assert!(!Offer { revision:1, ..offer.clone() }.current(s, SOURCE));
                assert!(!Offer { epoch:s.epoch + 1, ..offer }.current(s, SOURCE));
                let drafts = DraftsStore::global(cx);
                drafts.update(cx, |d, cx| {
                    d.load(cx);
                    d.set_draft(SOURCE, Draft::text("Mon brouillon"), cx);
                    assert!(d.flush(SOURCE, cx));
                });
                for child in [CHILD, "desk-occupied", "desk-changed", "desk-unavailable"] {
                    s.logs.insert(child.into(), TaskLog { loaded: true, ..Default::default() });
                    let r: ConversationForkReceipt = serde_json::from_value(json!({
                        "taskId":child,"source":SOURCE,"anchorTurn":8,"sourceRevision":2,
                        "sourceCreated":20,"sourceCreatedMs":33,"sourceTop":11,"created":129,"createdMs":1132,
                        "engine":"claude-bash","account":"cli","repo":"/test/source","conversationHistoryRevision":0,
                        "files":"shared","conversation":"recap",
                    })).unwrap();
                    let call = StepCall::Shared(Shared {
                        fork_id: child.into(), anchor: 8, top: 11,
                        scope: Scope { created:20, created_ms:33, identity:"4-8-12".into(),
                            repo:digest("/test/source"), account:digest("cli") },
                        response_digest:digest("Huit"),
                        edit:Some(Edit { turn:10, seq:100, digest:digest("Dix") }),
                    });
                    let mut step = Step::new(SOURCE, call, Some(2));
                    step.attachment_count = 1;
                    assert!(step.accepts(&Answer::Shared(Box::new(r.clone()))));
                    let verified = || Attachments::received(10, 1, vec![TurnAttachment {
                        name:"Original.txt".into(), size:2, base64:"aGk=".into(),
                    }]);
                    s.rewind_mut(SOURCE).target = Some(target());
                    s.rewind_mut(SOURCE).attachments = verified();
                    if child == "desk-occupied" {
                        drafts.update(cx, |d, cx| d.set_draft(child, Draft::text("Autre saisie"), cx));
                    }
                    if child == "desk-changed" {
                        s.register_shared(&r, 10, false);
                        s.declare_conversation_revision(child, 3);
                    }
                    if child == "desk-unavailable" {
                        s.rewind_mut(SOURCE).attachments = Attachments::Missing;
                    }
                    assert!(s.adopt_shared_message(&step, 10, r.clone(), false, cx));
                    assert_eq!(s.panes, [SOURCE]);
                    assert_eq!(s.tasks[child].state, TaskState::Closed);
                    assert_eq!(s.meta[child].mode, Some(PermissionMode::Plan));
                    assert_eq!(drafts.read(cx).draft(SOURCE).text, "Mon brouillon");
                    let d = drafts.read(cx).draft(child);
                    if child != CHILD {
                        assert!(s.rewind_mut(SOURCE).draft_skipped());
                        assert_eq!(d.text, if child == "desk-occupied" { "Autre saisie" } else { "" });
                        assert!(d.files.is_empty());
                        continue;
                    }
                    assert!(!s.rewind_mut(SOURCE).draft_skipped());
                    assert_eq!(d.text, "MANGUE");
                    assert_eq!(d.files.len(), 1);
                    assert_eq!(d.files[0].name, "Original.txt");
                    assert_eq!(drafts.read(cx).returned_message(child).unwrap().guides, ["En français."]);
                    drafts.update(cx, |d, cx| {
                        d.set_draft(child, Draft::text("Saisie plus récente"), cx);
                        assert!(d.flush(child, cx));
                        d.reset(cx);
                        d.load(cx);
                    });
                    s.rewind_mut(SOURCE).target = Some(target());
                    s.rewind_mut(SOURCE).attachments = verified();
                    assert!(s.adopt_shared_message(&step, 10, r, false, cx));
                    assert_eq!(drafts.read(cx).draft(child), Draft::text("Saisie plus récente"));
                    let marker = |ts| {
                        let mut row = entry(1, 0, Role::System, Block::Notice { kind:"conversation.forked".into(), text:"8".into() });
                        row.ts_ms = ts;
                        TaskLog { loaded:true, entries:vec![row], delta:None }
                    };
                    s.logs.insert(child.into(), marker(100));
                    s.shared_branch_guides(child, cx);
                    assert!(s.rewind(child).is_none());
                    s.logs.insert(child.into(), marker(1132));
                    s.shared_branch_guides(child, cx);
                    assert!(matches!(s.rewind(child).and_then(|state| state.outcome.as_ref()),
                        Some(Outcome::BranchGuides { turn:10, .. })));
                    s.add_rewind_guides(child, cx);
                    assert_eq!(drafts.read(cx).draft(child).text, "Saisie plus récente\n\nEn français.");
                    s.close_rewind(child, cx);
                    s.shared_branch_guides(child, cx);
                    assert!(s.rewind(child).is_none());
                }
            });
        });
    }
}
