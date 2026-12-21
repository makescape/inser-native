//! Environnement des tests du store : stockages en mémoire, store neuf posé en global, un
//! harness simulé instantané comme client.

use gpui_kit::{AppContext, Context, Entity, TestAppContext};

use crate::compose::storage::{LocalStore, set_local_store};
use crate::harness::mock::{MockHarness, MockOptions};
use crate::harness::{HarnessClient, TaskState, TaskView, set_harness_client};
use crate::persist::{Storage, set_storage};
use crate::store::AgentsStore;
use crate::toasts::{ToastsStore, Tone};

pub const A: &str = "desk-1795940000000-aaaaaa";
pub const B: &str = "desk-1795941000000-bbbbbb";
pub const C: &str = "desk-1795942000000-cccccc";

/// Un environnement neuf : stockages en mémoire, mock instantané sans démonstration, store vide.
pub fn fresh(cx: &mut TestAppContext) -> Entity<AgentsStore> {
    fresh_with(cx, MockOptions::instant())
}

pub fn fresh_with(cx: &mut TestAppContext, options: MockOptions) -> Entity<AgentsStore> {
    cx.update(|cx| {
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(options))));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link_retry_ms = 0;
            s.setup_poll_ms = 1;
            // La veille de vivacité a ses propres tests (`ui_flows`).
            s.liveness_ms = None;
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    })
}

/// Agit sur le store.
pub fn act<R>(store: &Entity<AgentsStore>, cx: &mut TestAppContext, f: impl FnOnce(&mut AgentsStore, &mut Context<AgentsStore>) -> R) -> R {
    store.update(cx, f)
}

/// Lit le store.
pub fn read<R>(store: &Entity<AgentsStore>, cx: &mut TestAppContext, f: impl FnOnce(&AgentsStore) -> R) -> R {
    store.read_with(cx, |s, _| f(s))
}

pub fn view(task_id: &str) -> TaskView {
    TaskView {
        task_id: task_id.into(),
        repo: "C:/Projets/inser".into(),
        engine: "claude".into(),
        account: None,
        instance: "claude".into(),
        isolation: None,
        state: TaskState::Idle,
        error: None,
    }
}

/// Trois tâches, la plus récente « c » ; deux volets ouverts sur a et b.
pub fn with_panes(store: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    act(store, cx, |s, _| {
        for id in [A, B, C] {
            s.tasks.insert(id.into(), view(id));
        }
        s.panes = vec![A.into(), B.into()];
    });
}

/// Texte de la dernière notification d'erreur, `None` sans notification.
pub fn last_error(cx: &mut TestAppContext) -> Option<String> {
    cx.update(|cx| {
        let toasts = ToastsStore::global(cx);
        toasts.read(cx).items().iter().rev().find(|t| t.tone == Tone::Error).map(|t| t.text.clone())
    })
}

/// La dernière notification (texte, libellé de son action, id).
pub fn last_toast(cx: &mut TestAppContext) -> Option<(String, Option<String>, u64)> {
    cx.update(|cx| {
        let toasts = ToastsStore::global(cx);
        toasts.read(cx).items().last().map(|t| (t.text.clone(), t.action.as_ref().map(|a| a.label.clone()), t.id))
    })
}

/// Laisse passer les tours simulés et les réponses du store.
pub fn settle(store: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    for _ in 0..20 {
        cx.run_until_parked();
        // Les relectures (connexion, mise à jour) attendent une minuterie : l'horloge avance.
        cx.executor().advance_clock(std::time::Duration::from_millis(5));
        cx.run_until_parked();
        let client = cx.update(crate::harness::harness_client);
        if let Some(mock) = client.mock() {
            mock.settle();
        }
        cx.run_until_parked();
    }
    let _ = store;
}

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::harness::{EventSink, HarnessEvent, HarnessFuture, HarnessTransport, Subscription};

/// Un abonnement remplacé : son numéro d'essai (1, 2…), le puits, et le mock pour déléguer.
pub type SubscribeHook = Arc<dyn Fn(usize, EventSink, &MockHarness) -> HarnessFuture<Subscription> + Send + Sync>;

/// Le mock, dont l'abonnement est remplacé (tests du lien) ; les appels passent tels quels.
pub struct Wrapped {
    pub mock: MockHarness,
    pub subscribe: SubscribeHook,
    pub calls: Arc<AtomicUsize>,
}

impl HarnessTransport for Wrapped {
    fn call(&self, method: &str, params: serde_json::Value) -> HarnessFuture<serde_json::Value> {
        self.mock.call(method, params)
    }
    fn subscribe(&self, sink: EventSink) -> HarnessFuture<Subscription> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        (self.subscribe)(n, sink, &self.mock)
    }
    fn as_mock(&self) -> Option<&MockHarness> {
        Some(&self.mock)
    }
}

/// Un mock dont les `failures` premiers abonnements sont refusés ; rend le compteur d'essais.
pub fn failing_first(cx: &mut TestAppContext, failures: usize) -> Arc<AtomicUsize> {
    let calls = Arc::new(AtomicUsize::new(0));
    let hook: SubscribeHook = Arc::new(move |n, sink, mock| {
        if n <= failures {
            let e = format!("daemon absent (essai {n})");
            Box::pin(async move { Err(e) })
        } else {
            mock.subscribe(sink)
        }
    });
    install(cx, Wrapped { mock: MockHarness::new(MockOptions::instant()), subscribe: hook, calls: calls.clone() });
    calls
}

/// Pose un transport comme client en service.
pub fn install(cx: &mut TestAppContext, transport: impl HarnessTransport) {
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(transport))));
}

/// Les textes des notifications d'erreur.
pub fn errors(cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| {
        let toasts = ToastsStore::global(cx);
        toasts.read(cx).items().iter().filter(|t| t.tone == Tone::Error).map(|t| t.text.clone()).collect()
    })
}

/// Le puits d'un abonnement simulé reçoit un arrêt.
pub fn lost(sink: &EventSink) {
    sink(HarnessEvent::Lost);
}
