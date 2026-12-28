//! Relevés de Bash, éphémères par défaut. Les deux états ont déjà été lus par le démon.
//! Ni le dépôt actuel ni un autre tour ne peuvent remplacer un relevé absent.

use super::*;
use crate::compose::excerpts::valid_relative_path;
use crate::harness::{
    DiffKind, FileChange, FileStatus, HarnessClient, SET_TURN_RETENTION_METHOD, TaskState,
    TurnChanges, TurnChangesCall, TurnChangesIndex, TurnRetentionCall, TurnRetentionReceipt,
    current_harness_client,
};
use crate::toasts::Tone;
use std::collections::HashSet;

fn request(id: &str, scope: &DiffScope, index: &TurnChangesIndex) -> Option<TurnChangesCall> {
    let turn = match scope {
        DiffScope::LastTurn => index.latest?,
        DiffScope::Turn(n) => u32::try_from(*n).ok()?,
        _ => return None,
    };
    (index.valid() && index.contains(turn)).then(|| TurnChangesCall {
        task_id: id.into(), turn, created: index.created, created_ms: index.created_ms,
    })
}

fn current(id: &str, scope: &DiffScope, repo: &str, client: &HarnessClient, cx: &App) -> Option<(u64, TurnChangesCall)> {
    let store = AgentsStore::try_global(cx)?;
    let s = store.read(cx);
    if !s.can_measure_turns(client, cx) || s.changes.get(id)?.data()?.repo != repo {
        return None;
    }
    Some((s.connection_generation(), request(id, scope, s.measured_turns(id)?)?))
}

/// Un relevé texte est complet des deux côtés. Un trou de numérotation
/// appellerait à tort un complément de lecture du dossier actuel.
fn complete(file: &FileChange) -> bool {
    if !valid_relative_path(&file.path) || file.status == FileStatus::R || file.old_path.is_some()
        || file.path.split('/').any(|p| p.eq_ignore_ascii_case(".git") || p == ".orcharness-attachments")
    {
        return false;
    }
    if file.binary {
        return file.lines.is_empty() && file.add == 0 && file.del == 0;
    }
    let (mut a, mut b, mut add, mut del) = (0, 0, 0, 0);
    for line in &file.lines {
        let left = line.kind != DiffKind::Add;
        let right = line.kind != DiffKind::Del;
        a += i64::from(left);
        b += i64::from(right);
        add += u32::from(!left);
        del += u32::from(!right);
        if line.a != left.then_some(a) || line.b != right.then_some(b) || line.text.contains(['\n', '\0']) {
            return false;
        }
    }
    (file.add, file.del) == (add, del)
        && match file.status {
            FileStatus::A => a == 0,
            FileStatus::D => b == 0,
            FileStatus::M => add > 0 || del > 0,
            FileStatus::R => false,
        }
}

fn view(call: &TurnChangesCall, scope: DiffScope, repo: &str, data: TurnChanges) -> Option<ScopeView> {
    let mut paths = HashSet::new();
    if data.repo != repo || data.task_id != call.task_id || data.turn != call.turn
        || data.created != call.created || data.created_ms != call.created_ms
        || data.files.len() > 200 || data.files.iter().map(|f| f.lines.len()).sum::<usize>() > 20_000
        || !data.files.iter().all(|f| paths.insert(&f.path) && complete(f))
    {
        return None;
    }
    let bound = |label| Bound { label, oid: None, ancestor_of: None };
    let n = data.turn;
    Some(ScopeView {
        checkout: None, scope, repo: data.repo,
        base: bound(tr_format!("Start of turn {n}", "Début du tour {n}")),
        head: bound(tr_format!("End of turn {n}", "Fin du tour {n}")),
        files: data.files.iter().map(DiffFile::from_measurement).collect(),
        files_omitted: data.omitted as usize, local: LocalSummary::default(),
        worktree_stamp: None, turn: Some(i64::from(n)), private: true,
    })
}

fn unavailable() -> String {
    tr(
        "No comparison for this turn. Unsaved measurements disappear when Bash closes.",
        "Aucun relevé pour ce tour. Les relevés non conservés disparaissent à la fermeture de Bash.",
    ).into()
}

/// Une remarque requiert les mêmes contrôles de visibilité que l’affichage.
pub(super) fn read(id: String, scope: DiffScope, repo: String, cx: &App) -> LocalBoxFuture<'static, Result<ScopeView, String>> {
    let refused = || futures::future::ready(Err(unavailable())).boxed_local();
    let Some(client) = current_harness_client(cx) else { return refused() };
    let Some((connection, call)) = current(&id, &scope, &repo, &client, cx) else { return refused() };
    let read = client.bash_turn_changes(call.clone());
    let later = cx.to_async();
    async move {
        let data = read.await.map_err(|_| unavailable())?;
        let same = later.update(|cx| current(&id, &scope, &repo, &client, cx))
            .is_some_and(|(active, wanted)| active == connection && wanted == call);
        if !same {
            return Err(unavailable());
        }
        view(&call, scope, &repo, data).ok_or_else(unavailable)
    }.boxed_local()
}

fn acknowledged(call: &TurnRetentionCall, reply: &TurnRetentionReceipt) -> bool {
    call.task_id == reply.task_id && call.turn == reply.turn
        && call.created == reply.created && call.created_ms == reply.created_ms
        && call.retain == reply.retained && call.expected_revision.checked_add(1) == Some(reply.revision)
}

fn unconfirmed() -> &'static str {
    tr("Couldn’t confirm the change. Refresh the turn before trying again.",
       "Modification non confirmée. Actualise le tour avant de réessayer.")
}

impl DiffCompare {
    /// La confirmation désigne la connexion, la vue et le tour physique,
    /// même si l'utilisateur a choisi « Dernier tour ».
    pub fn retention_offer(&self, id: &str, cx: &App) -> Option<(u64, u64, TurnRetentionCall)> {
        let client = current_harness_client(cx)?;
        let store = AgentsStore::try_global(cx)?;
        let s = store.read(cx);
        if !s.harness_offers(SET_TURN_RETENTION_METHOD) || self.running.contains_key(id)
            || !matches!(s.tasks.get(id)?.state, TaskState::Idle | TaskState::Closed)
        {
            return None;
        }
        let diff = self.diff_of(id);
        let repo = &s.changes.get(id)?.data()?.repo;
        let (connection, target) = current(id, &diff.scope, repo, &client, cx)?;
        let saved = s.measured_turns(id)?.retention.as_ref();
        let retain = !saved.is_some_and(|r| r.retained.contains(&target.turn));
        let expected_revision = saved.map_or(0, |r| r.revision);
        match &diff.state {
            ScopeState::Ready(view) if view.measured() && view.repo == *repo
                && view.turn == Some(i64::from(target.turn)) => {}
            // Un contenu illisible peut encore être retiré, sur preuve de son identité.
            ScopeState::Unavailable(_) if !retain => {}
            _ => return None,
        }
        (expected_revision < u32::MAX).then(|| (connection, self.revision(id), TurnRetentionCall {
            task_id: target.task_id, turn: target.turn, created: target.created, created_ms: target.created_ms,
            expected_revision, retain,
        }))
    }

    pub fn set_retention(&self, expected: (u64, u64, TurnRetentionCall), cx: &mut Context<Self>) -> Task<()> {
        if self.retention_offer(&expected.2.task_id, cx).as_ref() != Some(&expected) {
            AgentsStore::toast(cx, unconfirmed(), Tone::Warning);
            return Task::ready(());
        }
        let (connection, _, call) = expected;
        let Some(client) = current_harness_client(cx) else { return Task::ready(()) };
        let store = AgentsStore::global(cx);
        let send = client.set_turn_retention(call.clone());
        cx.spawn(async move |_, cx| {
            let result = send.await;
            store.update(cx, |s, cx| {
                if s.connection_generation() != connection || !s.can_measure_turns(&client, cx)
                    || !s.session_connected(&call.task_id)
                {
                    return;
                }
                // Même après une perte d’accusé, l’index du démon seul fait foi.
                let saved = s.measured_turns(&call.task_id).filter(|i| {
                    i.created == call.created && i.created_ms == call.created_ms
                }).map(|i| i.retention.as_ref().map_or(0, |r| r.revision));
                if saved == Some(call.expected_revision) {
                    let n = call.turn;
                    let (message, tone) = match result {
                        Ok(r) if acknowledged(&call, &r) => {
                            let text = if call.retain {
                                tr_format!("Turn {n} saved for 24 hours.", "Relevé du tour {n} conservé 24 h.")
                            } else {
                                tr_format!("Forgot the measurement for turn {n}.", "Relevé du tour {n} oublié.")
                            };
                            (text, Tone::Success)
                        }
                        Err(e) if e == "The Bash turn retention limit was reached. Forget a retained turn first." => (
                            tr("Storage limit reached. Forget a saved measurement first.",
                               "Limite atteinte. Oublie d’abord un relevé conservé.").into(), Tone::Warning,
                        ),
                        _ => (unconfirmed().into(), Tone::Warning),
                    };
                    AgentsStore::toast(cx, message, tone);
                }
                s.load_changes(&call.task_id, cx).detach();
            });
        })
    }

    pub(super) fn read_measurement(
        &mut self, id: String, scope: DiffScope, repo: String, generation: u64, cx: &mut Context<Self>,
    ) -> Task<()> {
        let read = read(id.clone(), scope, repo, cx);
        cx.spawn(async move |this, cx| {
            let state = match read.await {
                Ok(view) => ScopeState::Ready(view),
                Err(reason) => ScopeState::Unavailable(reason),
            };
            let _ = this.update(cx, |d, cx| d.answered(&id, generation, Some(state), cx));
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{DiffLine, HarnessStatus, SessionProtocols};
    use serde_json::json;

    fn index() -> TurnChangesIndex {
        TurnChangesIndex { created: 4, created_ms: 12, available: vec![1, 3], latest: Some(3), retention: None }
    }

    #[test]
    fn measured_turn_never_guesses_the_last_visible_turn() {
        let mut i = index();
        assert_eq!(request("a", &DiffScope::LastTurn, &i), request("a", &DiffScope::Turn(3), &i));
        i.latest = Some(4);
        for scope in [DiffScope::LastTurn, DiffScope::Session, DiffScope::Local, DiffScope::Turn(2), DiffScope::Turn(-1), DiffScope::Turn(i64::MAX)] {
            assert!(request("a", &scope, &i).is_none());
        }
        let call = request("a", &DiffScope::Turn(1), &i).unwrap();
        assert_eq!((call.task_id.as_str(), call.created, call.created_ms, call.turn), ("a", 4, 12, 1));
        for available in [vec![1, 1], vec![1, 0], vec![0, 1], vec![3, 1], vec![1, 5]] {
            let other = TurnChangesIndex { available, ..i.clone() };
            assert!(request("a", &DiffScope::Turn(1), &other).is_none());
        }
        i.latest = None;
        assert!(!i.valid());
        i.available.clear();
        assert!(i.valid());
        i.created = 0;
        assert!(!i.valid());
    }

    #[test]
    fn measured_turn_announcement_is_optional_and_bash_only() {
        let status = |version: &str, protocol, offer| {
            let status: HarnessStatus = serde_json::from_value(json!({
                "rpcProtocol":protocol, "version":version, "available":true, "turnChangesProtocol":offer,
            })).unwrap();
            SessionProtocols::from_status(&status).turn_changes_protocol
        };
        assert_eq!(status("orcharness-bash dev", 4, json!(1)), Some(1));
        assert_eq!(status("orcharness-bash dev", 4, json!(true)), None);
        assert_eq!(status("orcharness-bash dev", 3, json!(1)), None);
        assert_eq!(status("orcharness-kernel dev", 4, json!(1)), None);
    }

    #[test]
    fn dev_ins_265_receipt_binds_the_decision_to_one_turn_and_revision() {
        let call = TurnRetentionCall {
            task_id: "a".into(), turn: 8, created: 4, created_ms: 12, expected_revision: 3, retain: false,
        };
        let good = TurnRetentionReceipt {
            task_id: "a".into(), turn: 8, created: 4, created_ms: 12, revision: 4, retained: false,
        };
        assert!(acknowledged(&call, &good));
        for stale in [
            TurnRetentionReceipt { task_id: "b".into(), ..good.clone() },
            TurnRetentionReceipt { turn: 7, ..good.clone() },
            TurnRetentionReceipt { created: 5, ..good.clone() },
            TurnRetentionReceipt { created_ms: 13, ..good.clone() },
            TurnRetentionReceipt { revision: 3, ..good.clone() },
            TurnRetentionReceipt { retained: true, ..good.clone() },
        ] {
            assert!(!acknowledged(&call, &stale));
        }
    }

    #[test]
    fn dev_ins_265_only_bash_announces_turn_retention() {
        let announced = |version: &str, protocol, offer| {
            let status: HarnessStatus = serde_json::from_value(json!({
                "rpcProtocol":protocol, "version":version, "available":true, "turnRetentionProtocol":offer,
            })).unwrap();
            SessionProtocols::from_status(&status).turn_retention_protocol
        };
        assert_eq!(announced("orcharness-bash dev", 4, json!(1)), Some(1));
        assert_eq!(announced("orcharness-bash dev", 4, json!(true)), None);
        assert_eq!(announced("orcharness-bash dev", 3, json!(1)), None);
        assert_eq!(announced("orcharness-kernel dev", 4, json!(1)), None);
    }

    #[test]
    fn dev_ins_265_never_offer_an_ambiguous_retained_turn() {
        let valid = |revision, retained| {
            let mut raw = serde_json::to_value(index()).unwrap();
            raw["retention"] = json!({"revision":revision, "retained":retained});
            serde_json::from_value::<TurnChangesIndex>(raw).is_ok_and(|index| index.valid())
        };
        assert!(valid(1, vec![1]));
        assert!(valid(2, vec![1, 3]));
        assert!(valid(3, vec![]));
        assert!(!valid(0, vec![1]));
        for stale in [vec![2], vec![1, 1], vec![3, 1], vec![0], vec![1, 2, 3]] {
            assert!(!valid(4, stale));
        }
    }

    #[test]
    fn measured_turn_checks_both_identity_and_complete_numbering() {
        let scope = DiffScope::LastTurn;
        let call = request("a", &scope, &index()).unwrap();
        let data = TurnChanges {
            task_id: "a".into(), repo: "/p".into(), turn: 3, created: 4, created_ms: 12, omitted: 2,
            files: vec![FileChange {
                old_path: None,
                path: "remise.py".into(), status: FileStatus::M, add: 1, del: 1, binary: false,
                lines: vec![
                    DiffLine { kind: DiffKind::Context, a: Some(1), b: Some(1), text: "def remise(prix):".into() },
                    DiffLine { kind: DiffKind::Del, a: Some(2), b: None, text: "    return prix * 0.80".into() },
                    DiffLine { kind: DiffKind::Add, a: None, b: Some(2), text: "    return prix * 0.70".into() },
                ],
            }],
        };
        let read = |response| view(&call, scope.clone(), "/p", response);
        let got = read(data.clone()).unwrap();
        assert!(got.measured());
        assert_eq!(got.files_omitted, 2);
        assert_eq!(got.turn, Some(3));
        assert_eq!(got.files[0].rows[2].text, "    return prix * 0.70");
        assert!(read(TurnChanges { repo: "/other".into(), ..data.clone() }).is_none());
        assert!(read(TurnChanges { task_id: "b".into(), ..data.clone() }).is_none());
        assert!(read(TurnChanges { turn: 1, ..data.clone() }).is_none());
        assert!(read(TurnChanges { created: 5, ..data.clone() }).is_none());
        assert!(read(TurnChanges { created_ms: 13, ..data.clone() }).is_none());
        let mut duplicate = data.clone();
        duplicate.files.extend(data.files.iter().cloned());
        assert!(read(duplicate).is_none());
        let file = &data.files[0];
        let invalid = |path: &str| !complete(&FileChange { path: path.into(), ..file.clone() });
        assert!(invalid("../remise.py") && invalid("p/") && invalid("d/.git/config"));
        assert!(!complete(&FileChange { add: 2, ..file.clone() }));
        assert!(!complete(&FileChange { binary: true, ..file.clone() }));
        let mut gap = data;
        gap.files[0].lines[2].b = Some(3);
        assert!(read(gap).is_none());
    }
}
