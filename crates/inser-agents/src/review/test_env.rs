//! Environnement des tests de la colonne (copie des outils de `store::tests::common`) :
//! stockages en mémoire, store neuf posé en global, harness simulé instantané.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gpui_kit::{AppContext, Context, Entity, Task, TestAppContext};
use serde_json::Value;

use crate::compose::storage::{LocalStore, set_local_store};
use crate::harness::mock::{MockHarness, MockOptions};
use crate::harness::{HarnessClient, PermissionMode, Placement, harness_client, set_harness_client};
use crate::persist::{Storage, set_storage};
use crate::store::{AgentsStore, NewTask};
use crate::toasts::{ToastsStore, Tone};

pub fn fresh_with(cx: &mut TestAppContext, options: MockOptions) -> Entity<AgentsStore> {
    cx.update(|cx| {
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(options))));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link_retry_ms = 0;
            s.setup_poll_ms = 0;
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    })
}

/// Le mock instantané des tests, graine 7.
pub fn options() -> MockOptions {
    MockOptions { seed: Some(7), ..MockOptions::instant() }
}

pub fn act<R>(store: &Entity<AgentsStore>, cx: &mut TestAppContext, f: impl FnOnce(&mut AgentsStore, &mut Context<AgentsStore>) -> R) -> R {
    store.update(cx, f)
}

pub fn read<R>(store: &Entity<AgentsStore>, cx: &mut TestAppContext, f: impl FnOnce(&AgentsStore) -> R) -> R {
    store.read_with(cx, |s, _| f(s))
}

pub fn mock(cx: &mut TestAppContext) -> MockHarness {
    cx.update(harness_client).mock().cloned().expect("mock")
}

/// Laisse passer les tours simulés et les réponses des stores.
pub fn settle(cx: &mut TestAppContext) {
    for _ in 0..20 {
        cx.run_until_parked();
        // Les relectures attendent une minuterie : l'horloge avance.
        cx.executor().advance_clock(std::time::Duration::from_millis(5));
        cx.run_until_parked();
        if let Some(m) = cx.update(harness_client).mock() {
            m.settle();
        }
        cx.run_until_parked();
    }
}

/// Attend une tâche en laissant tourner le mock.
pub async fn wait<T: 'static>(task: Task<T>, cx: &mut TestAppContext) -> T {
    settle(cx);
    let out = task.await;
    settle(cx);
    out
}

pub async fn connected(store: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    let t = act(store, cx, |s, cx| s.connect(cx));
    wait(t, cx).await;
}

/// Une session démarrée sur `repo`, son premier tour fini, changements et fil lus.
pub async fn session(store: &Entity<AgentsStore>, cx: &mut TestAppContext, repo: &str, placement: Placement) -> String {
    connected(store, cx).await;
    let t = act(store, cx, |s, cx| {
        s.start_task(
            NewTask {
                repo: Some(repo.into()),
                engine: "claude".into(),
                placement: Some(placement),
                mode: Some(PermissionMode::Auto),
                consigne: "Premier tour.".into(),
                ..Default::default()
            },
            cx,
        )
    });
    let id = wait(t, cx).await.expect("session démarrée");
    let t = act(store, cx, |s, cx| s.load_changes(&id, cx));
    wait(t, cx).await;
    let t = act(store, cx, |s, cx| s.load_transcript(&id, true, cx));
    wait(t, cx).await;
    id
}

/// Remplace `method` du mock : `before` reçoit les paramètres, puis l'appel réel part ;
/// `after` peut changer la réponse. Rend le compteur d'appels.
pub fn wrap(
    mock: &MockHarness,
    method: &'static str,
    before: impl Fn(&Value) + Send + Sync + 'static,
    after: impl Fn(Result<Value, String>) -> Result<Value, String> + Send + Sync + 'static,
) -> Arc<AtomicUsize> {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let after = Arc::new(after);
    mock.set_override(
        method,
        Some(Arc::new(move |params: Value, m: &MockHarness| {
            count.fetch_add(1, Ordering::SeqCst);
            before(&params);
            let real = m.real_call(method, params);
            let after = after.clone();
            Box::pin(async move { after(real.await) })
        })),
    );
    calls
}

/// Inscrit un crochet de libération qui note la session lâchée.
pub fn on_release(store: &Entity<AgentsStore>, cx: &mut TestAppContext, log: Rc<RefCell<Vec<String>>>, text: &'static str) -> u64 {
    act(store, cx, |s, _| {
        s.on_session_release(Rc::new(move |id: String, _cx| {
            log.borrow_mut().push(if text.is_empty() { id } else { text.to_string() });
            Task::ready(())
        }))
    })
}

/// La dernière notification (texte, ton).
pub fn last_toast(cx: &mut TestAppContext) -> Option<(String, Tone)> {
    cx.update(|cx| ToastsStore::global(cx).read(cx).items().last().map(|t| (t.text.clone(), t.tone)))
}

pub fn toasts_empty(cx: &mut TestAppContext) -> bool {
    cx.update(|cx| ToastsStore::global(cx).read(cx).items().is_empty())
}
