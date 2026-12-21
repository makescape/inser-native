//! US38 · Interruptions complémentaires (I62-A02) : annulation avant la réponse de l'hôte,
//! révocation pendant la lecture de la liste des prompts, session fermée pendant le rendu.
//! Sur le double hors ligne (`AuthFixture`), liens `.invalid`, aucun sondage automatique.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use futures::channel::oneshot;
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use serde_json::{Value, json};

use crate::compose::drafts::{Draft, DraftsStore};
use crate::harness::mock::{MockHarness, MockOptions};
use crate::harness::{HarnessClient, HarnessTransport as _, McpStatus, McpStatusKind, TaskState, TaskView, set_harness_client};
use crate::persist::Storage;
use crate::store::{AgentsStore, HarnessLink};

use super::auth::{AttemptEnd, AttemptPhase, Invalidation, LOGIN, LOGIN_CANCEL, McpAuth, PROMPT, PROMPTS, PreviewPhase};
use super::auth_fixture::{AuthFixture, FIXTURE_ID, FIXTURE_NAME};
use super::fixture::{PresenceFixture, server};
use super::presence::{McpPresence, StaleReason};

const A: &str = "desk-1795940000000-aaaaaa";
const B: &str = "desk-1795941000000-bbbbbb";
const DRAFT: &str = "Mon brouillon déjà commencé";

struct Host {
    store: Entity<AgentsStore>,
    mock: MockHarness,
    fixture: AuthFixture,
    presence: Entity<McpPresence>,
    auth: Entity<McpAuth>,
    drafts: Entity<DraftsStore>,
}

fn task(id: &str, repo: &str) -> TaskView {
    TaskView {
        task_id: id.into(),
        repo: repo.into(),
        engine: "claude".into(),
        account: Some("compte-1".into()),
        instance: "claude".into(),
        isolation: None,
        state: TaskState::Idle,
        error: None,
    }
}

fn host(cx: &mut TestAppContext) -> Host {
    let mock = MockHarness::new(MockOptions { plan_decision: true, ..MockOptions::instant() });
    let presence_fixture = PresenceFixture::install(&mock, &[(A, vec![server("docs", McpStatus::Pending)]), (B, vec![])]);
    let fixture = AuthFixture::install(&mock, &presence_fixture, &[A, B]);
    let methods: Vec<String> = serde_json::from_value(MockHarness::block_on(mock.call("harness_methods", Value::Null)).unwrap()).unwrap();
    let (store, presence, auth, drafts) = cx.update(|cx| {
        crate::persist::set_storage(cx, Storage::memory());
        crate::compose::storage::set_local_store(cx, crate::compose::storage::LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        let mut s = AgentsStore::empty();
        s.connected = true;
        s.link = HarnessLink::Ready;
        s.harness_methods = Some(methods.into_iter().collect::<HashSet<_>>());
        s.tasks.insert(A.into(), task(A, "/projets/a"));
        s.tasks.insert(B.into(), task(B, "/projets/b"));
        let store = cx.new(|_| s);
        AgentsStore::set_global(cx, store.clone());
        let drafts = DraftsStore::global(cx);
        drafts.update(cx, |d, cx| {
            d.save_delay = std::time::Duration::ZERO;
            d.loaded = true;
            d.set_draft(A, Draft::text(DRAFT), cx);
        });
        let presence = McpPresence::global(cx);
        presence.update(cx, |p, _| p.set_clock(|| 1_000));
        let auth = McpAuth::global(cx);
        auth.update(cx, |a, _| {
            a.set_clock(|| 1_000);
            a.set_poll(None);
        });
        (store, presence, auth, drafts)
    });
    cx.run_until_parked();
    mock.clear_calls();
    Host { store, mock, fixture, presence, auth, drafts }
}

type Pending = Arc<Mutex<Vec<oneshot::Sender<Result<Value, String>>>>>;

/// Retient les réponses de `method` jusqu'à [`release`] ; l'appel, lui, est bien noté.
fn held(mock: &MockHarness, method: &'static str) -> Pending {
    let pending: Pending = Arc::default();
    let keep = pending.clone();
    mock.set_override(
        method,
        Some(Arc::new(move |_, _| {
            let (tx, rx) = oneshot::channel();
            keep.lock().unwrap().push(tx);
            Box::pin(async move { rx.await.unwrap_or_else(|_| Err("abandon".into())) })
        })),
    );
    pending
}

fn release(pending: &Pending, reply: Result<Value, String>) {
    for tx in pending.lock().unwrap().drain(..) {
        let _ = tx.send(reply.clone());
    }
}

fn load(h: &Host, cx: &mut TestAppContext, task: &str) {
    h.presence.update(cx, |p, cx| p.load(task, cx).detach());
    cx.run_until_parked();
}

fn kind(h: &Host, cx: &mut TestAppContext, task: &str) -> Option<McpStatusKind> {
    h.presence.read_with(cx, |p, _| p.slot(task)?.read.as_ref()?.server(FIXTURE_ID).map(|s| s.status.kind()))
}

fn phase(h: &Host, cx: &mut TestAppContext, task: &str) -> Option<AttemptPhase> {
    h.auth.read_with(cx, |a, _| a.slot(task).and_then(|s| s.attempt.as_ref()).map(|t| t.phase))
}

fn usable(h: &Host, cx: &mut TestAppContext, task: &str) -> usize {
    h.auth.update(cx, |a, cx| a.usable_prompts(task, cx).len())
}

fn draft(h: &Host, cx: &mut TestAppContext, task: &str) -> String {
    h.drafts.read_with(cx, |d, _| d.draft(task).text)
}

/// Autorisé jusqu'à la relecture connectée, liste lue.
fn authorized(h: &Host, cx: &mut TestAppContext, task: &str) {
    load(h, cx, task);
    h.auth.update(cx, |a, cx| a.start(task, FIXTURE_ID, cx).detach());
    cx.run_until_parked();
    let login = *h.fixture.logins().last().unwrap();
    h.fixture.complete(login);
    h.auth.update(cx, |a, cx| a.check(task, cx).detach());
    cx.run_until_parked();
    assert_eq!(phase(h, cx, task), Some(AttemptPhase::Connected));
    assert_eq!(usable(h, cx, task), 1);
}

/// AC-38.2 : « Annuler » avant que l'hôte ait répondu à `harness_mcp_login`. La tentative est
/// dite annulée tout de suite ; quand la réponse arrive, elle est annulée une seule fois côté
/// hôte, son lien n'est jamais gardé, le serveur reste non connecté et rien n'est proposé.
#[gpui_kit::test]
fn annulation_avant_la_reponse_de_l_hote(cx: &mut TestAppContext) {
    let h = host(cx);
    load(&h, cx, A);
    let gate = held(&h.mock, LOGIN);
    h.auth.update(cx, |a, cx| a.start(A, FIXTURE_ID, cx).detach());
    cx.run_until_parked();
    assert_eq!(phase(&h, cx, A), Some(AttemptPhase::Starting));
    h.auth.update(cx, |a, cx| a.cancel(A, cx).detach());
    cx.run_until_parked();
    assert_eq!(phase(&h, cx, A), Some(AttemptPhase::Ended(AttemptEnd::Cancelled)));
    assert!(h.mock.calls_to(LOGIN_CANCEL).is_empty(), "pas encore de numéro à annuler");
    // La réponse tardive (tentative ouverte, lien fourni) arrive.
    release(&gate, Ok(json!({"login": 9, "server": FIXTURE_NAME, "url": "https://auth.fixture.invalid/authorize?state=tardif",
        "redirectUri": "http://callback.fixture.invalid/oauth", "registration": "registered", "state": {"status": "waiting"}})));
    cx.run_until_parked();
    assert_eq!(h.mock.calls_to(LOGIN_CANCEL), [json!({"login": 9})], "une seule annulation côté hôte");
    assert_eq!(phase(&h, cx, A), Some(AttemptPhase::Ended(AttemptEnd::Cancelled)), "la réponse tardive ne rouvre rien");
    assert!(h.auth.read_with(cx, |a, _| a.slot(A).unwrap().attempt.as_ref().unwrap().link().is_none()));
    let shown = h.auth.read_with(cx, |a, _| format!("{:?}", a.slots()));
    assert!(!shown.contains("tardif") && !shown.contains("callback"), "{shown}");
    // Vérifier ne relit pas l'ancienne tentative ; aucun prompt.
    h.auth.update(cx, |a, cx| a.check(A, cx).detach());
    cx.run_until_parked();
    assert!(h.mock.calls_to(super::auth::LOGIN_STATUS).is_empty());
    load(&h, cx, A);
    assert_eq!(kind(&h, cx, A), Some(McpStatusKind::NeedsAuth));
    assert!(h.mock.calls_to(PROMPTS).is_empty());
    assert_eq!(usable(&h, cx, A), 0);
}

/// Recette : révocation pendant la lecture de la liste des prompts. La liste est invalidée tout
/// de suite ; la réponse tardive (qui contient encore `hello`) est écartée ; aucun prompt n'est
/// utilisable ni rendu ; le brouillon reste intact. Relire la liste après coup la rend vide.
#[gpui_kit::test]
fn revocation_pendant_la_lecture_de_la_liste(cx: &mut TestAppContext) {
    let h = host(cx);
    authorized(&h, cx, A);
    let gate = held(&h.mock, PROMPTS);
    h.auth.update(cx, |a, cx| a.load_prompts(A, cx).detach());
    cx.run_until_parked();
    assert!(h.auth.read_with(cx, |a, _| a.slot(A).unwrap().prompts_loading));
    h.auth.update(cx, |a, cx| a.revoke(A, FIXTURE_ID, cx).detach());
    cx.run_until_parked();
    h.auth.read_with(cx, |a, _| {
        let slot = a.slot(A).unwrap();
        assert!(!slot.prompts_loading && slot.prompts.is_none());
        assert_eq!(slot.invalidated, Some(Invalidation::Revoked));
    });
    release(
        &gate,
        Ok(json!([{"server": FIXTURE_NAME, "name": "hello", "command": "fixture:hello", "arguments": [{"name": "topic", "required": true}]}])),
    );
    cx.run_until_parked();
    assert!(h.auth.read_with(cx, |a, _| a.slot(A).unwrap().prompts.is_none()), "réponse tardive écartée");
    assert_eq!(usable(&h, cx, A), 0);
    h.mock.clear_calls();
    h.auth.update(cx, |a, cx| a.render(A, FIXTURE_NAME, "hello", vec![("topic".into(), "oranges".into())], cx).detach());
    cx.run_until_parked();
    assert!(h.mock.calls_to(PROMPT).is_empty(), "aucun rendu avec la liste écartée");
    assert_eq!(draft(&h, cx, A), DRAFT);
    assert_eq!(kind(&h, cx, A), Some(McpStatusKind::NeedsAuth));
}

/// Changement de tâche : la session se ferme pendant le rendu. La liste et l'aperçu sont
/// écartés (session disparue), la réponse tardive aussi, aucune insertion n'est possible et le
/// brouillon reste intact. Rien d'autre que les opérations MCP n'est parti.
#[gpui_kit::test]
fn session_fermee_pendant_le_rendu(cx: &mut TestAppContext) {
    let h = host(cx);
    authorized(&h, cx, A);
    let gate = held(&h.mock, PROMPT);
    h.auth.update(cx, |a, cx| a.render(A, FIXTURE_NAME, "hello", vec![("topic".into(), "oranges".into())], cx).detach());
    cx.run_until_parked();
    assert!(matches!(h.auth.read_with(cx, |a, _| a.slot(A).unwrap().preview.as_ref().map(|p| p.phase.clone())), Some(PreviewPhase::Rendering)));
    h.store.update(cx, |s, cx| {
        s.tasks.shift_remove(A);
        s.changed(cx);
    });
    cx.run_until_parked();
    h.auth.read_with(cx, |a, _| {
        let slot = a.slot(A).unwrap();
        assert!(slot.preview.is_none() && slot.prompts.is_none());
        assert_eq!(slot.invalidated, Some(Invalidation::Stale(StaleReason::TaskGone)));
    });
    release(&gate, Ok(json!({"text": "Read oranges locally."})));
    cx.run_until_parked();
    assert!(h.auth.read_with(cx, |a, _| a.slot(A).unwrap().preview.is_none()), "réponse tardive écartée");
    assert!(h.auth.update(cx, |a, cx| a.insert(A, cx)).is_err());
    assert_eq!(draft(&h, cx, A), DRAFT);
    assert!(h.mock.calls().iter().all(|(m, _)| m.starts_with("harness_mcp_")), "{:?}", h.mock.calls());
}
