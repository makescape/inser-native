//! AU-02 · Contrat de remise sur un stockage en mémoire, sans centre de notifications.
use super::*;
use crate::harness::{QuestionRequest, TaskState, TaskView};
use gpui_kit::TestAppContext;

fn setup(cx: &mut TestAppContext) -> Entity<AttentionStore> {
    cx.update(|cx| {
        crate::persist::set_storage(cx, Storage::memory());
        let agents = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.tasks.insert("a".into(), TaskView {
                task_id: "a".into(),
                repo: "synth".into(),
                engine: "claude".into(),
                account: None,
                instance: "claude".into(),
                isolation: None,
                state: TaskState::Idle,
                error: None,
            });
            s
        });
        AgentsStore::set_global(cx, agents);
        let store = AttentionStore::global(cx);
        store.update(cx, |a, cx| {
            a.set_settings(|v| v.system = true, cx).unwrap();
        });
        store
    })
}

fn question(store: &Entity<AttentionStore>, id: &str, cx: &mut TestAppContext) {
    store.update(cx, |a, cx| {
        a.agents.update(cx, |s, _| {
            s.questions.insert(id.into(), QuestionRequest {
                id: id.into(),
                task_id: "a".into(),
                turn: 1,
                questions: vec![],
            });
        });
        a.refresh(cx);
    });
}

struct Failed;

impl SystemNotifier for Failed {
    fn permission(&self) -> NotifyPermission {
        NotifyPermission::Granted
    }

    fn deliver(&self, _: &SystemAlert, _: &App) -> Result<Option<Task<bool>>, String> {
        Err("refused".into())
    }

    fn withdraw(&self, _: &str, _: &App) {}
}

#[gpui_kit::test]
fn attention_echec_du_depot_jamais_annonce_comme_remis(cx: &mut TestAppContext) {
    let store = setup(cx);
    store.update(cx, |a, cx| a.set_notifier(Rc::new(Failed), cx));
    question(&store, "q", cx);
    store.update(cx, |a, cx| {
        a.wake(cx);
        assert_eq!(a.count(), 1);
        let item = &a.items()[0];
        assert!(!item.pending(&a.settings(), a.now()));
        assert_eq!(item.state.via, Some(Delivery::Withheld));
    });
}

// Canaux de test de l'ordonnancement GPUI. Ils n'interrogent ni ne remplacent
// macOS dans l'application.
use futures::channel::oneshot;
use std::cell::RefCell;
use std::collections::VecDeque;

#[derive(Default)]
struct Deferred {
    checks: RefCell<VecDeque<(bool, oneshot::Sender<NotifyPermission>)>>,
    receipts: RefCell<VecDeque<oneshot::Sender<bool>>>,
    withdrawn: RefCell<Vec<String>>,
    events: RefCell<Vec<AttentionEvent>>,
}

impl SystemNotifier for Deferred {
    fn permission(&self) -> NotifyPermission {
        NotifyPermission::Checking
    }

    fn check(&self, user_enabled: bool, cx: &App) -> Option<Task<NotifyPermission>> {
        let (sender, receiver) = oneshot::channel();
        self.checks.borrow_mut().push_back((user_enabled, sender));
        Some(cx.background_executor().spawn(async move {
            receiver.await.unwrap_or(NotifyPermission::Unavailable)
        }))
    }

    fn deliver(&self, _: &SystemAlert, cx: &App) -> Result<Option<Task<bool>>, String> {
        let (sender, receiver) = oneshot::channel();
        self.receipts.borrow_mut().push_back(sender);
        Ok(Some(cx.background_executor().spawn(async move { receiver.await.unwrap_or(false) })))
    }

    fn withdraw(&self, id: &str, _: &App) {
        self.withdrawn.borrow_mut().push(id.to_owned());
    }
}

impl Deferred {
    fn install(store: &Entity<AttentionStore>, cx: &mut TestAppContext) -> Rc<Self> {
        let notifier = Rc::new(Deferred::default());
        let events = notifier.clone();
        cx.update(|cx| {
            cx.subscribe(store, move |_, event: &AttentionEvent, _| {
                events.events.borrow_mut().push(event.clone());
            }).detach();
        });
        store.update(cx, |a, cx| a.set_notifier(notifier.clone(), cx));
        notifier
    }

    fn answer(&self, status: NotifyPermission, user_enabled: bool, cx: &mut TestAppContext) {
        let (asked, reply) = self.checks.borrow_mut().pop_front().expect("lecture attendue");
        assert_eq!(asked, user_enabled);
        reply.send(status).unwrap();
        cx.run_until_parked();
    }

    fn receipt(&self, accepted: bool, cx: &mut TestAppContext) {
        self.receipts.borrow_mut().pop_front().expect("dépôt attendu").send(accepted).unwrap();
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn attention_refus_puis_accord_seulement_pour_la_demande_suivante(cx: &mut TestAppContext) {
    let store = setup(cx);
    let notifier = Deferred::install(&store, cx);
    question(&store, "q", cx);
    store.update(cx, |a, cx| {
        a.refresh(cx);
        assert!(a.items()[0].pending(&a.settings(), a.now()));
        assert_eq!(a.permission(), NotifyPermission::Checking);
    });
    assert_eq!(notifier.checks.borrow().len(), 1);
    assert!(notifier.receipts.borrow().is_empty());
    notifier.answer(NotifyPermission::Denied, false, cx);
    store.update(cx, |a, cx| {
        assert_eq!(a.permission(), NotifyPermission::Denied);
        assert_eq!(a.items()[0].state.via, Some(Delivery::Withheld));
        a.wake(cx);
    });
    notifier.answer(NotifyPermission::Granted, false, cx);
    assert!(notifier.receipts.borrow().is_empty());
    question(&store, "q2", cx);
    assert!(notifier.receipts.borrow().is_empty(), "nouvelle lecture avant dépôt");
    notifier.answer(NotifyPermission::Granted, false, cx);
    store.update(cx, |a, cx| {
        a.refresh(cx);
        assert_eq!(a.count(), 2);
        assert!(a.items().iter().all(|i| i.state.via == Some(Delivery::Withheld)));
    });
    assert!(notifier.events.borrow().is_empty());
    assert_eq!(notifier.receipts.borrow().len(), 1);
    notifier.receipt(true, cx);
    assert_eq!(notifier.events.borrow().len(), 1);
    store.update(cx, |a, _| {
        let item = a.items().iter().find(|i| i.source.key.request == "q2").unwrap();
        assert_eq!(item.state.via, Some(Delivery::System));
        assert_eq!(notifier.events.borrow()[0], AttentionEvent::Delivered {
            key: item.id.clone(), via: Delivery::System,
        });
    });
}

#[gpui_kit::test]
fn attention_refus_du_depot_relit_le_statut_sans_renvoyer(cx: &mut TestAppContext) {
    let store = setup(cx);
    let notifier = Deferred::install(&store, cx);
    question(&store, "q", cx);
    notifier.answer(NotifyPermission::Granted, false, cx);
    notifier.receipt(false, cx);
    notifier.answer(NotifyPermission::Denied, false, cx);
    store.update(cx, |a, cx| {
        a.refresh(cx);
        assert_eq!(a.permission(), NotifyPermission::Denied);
        assert_eq!(a.items()[0].state.via, Some(Delivery::Withheld));
    });
    assert!(notifier.events.borrow().is_empty());
    assert!(notifier.receipts.borrow().is_empty());
    assert!(notifier.checks.borrow().is_empty());
}

#[gpui_kit::test]
fn attention_reponse_tardive_apres_deconnexion_est_ecartee(cx: &mut TestAppContext) {
    let store = setup(cx);
    let notifier = Deferred::install(&store, cx);
    question(&store, "q", cx);
    store.update(cx, |a, cx| {
        a.agents.update(cx, |s, _| s.connected = false);
        a.refresh(cx);
    });
    let (_, reply) = notifier.checks.borrow_mut().pop_front().unwrap();
    let _ = reply.send(NotifyPermission::Granted);
    cx.run_until_parked();
    assert!(notifier.receipts.borrow().is_empty());
    store.update(cx, |a, cx| {
        a.agents.update(cx, |s, _| s.connected = true);
        a.refresh(cx);
    });
    notifier.answer(NotifyPermission::Denied, false, cx);
    assert!(notifier.receipts.borrow().is_empty());
    assert!(notifier.events.borrow().is_empty());
}

#[gpui_kit::test]
fn attention_retrait_si_resolution_entre_depot_et_recu(cx: &mut TestAppContext) {
    let store = setup(cx);
    let notifier = Deferred::install(&store, cx);
    question(&store, "q", cx);
    notifier.answer(NotifyPermission::Granted, false, cx);
    let id = store.update(cx, |a, cx| {
        a.agents.update(cx, |s, _| s.questions.clear());
        a.items()[0].id.clone()
    });
    notifier.receipt(true, cx);
    assert_eq!(*notifier.withdrawn.borrow(), [id]);
    assert!(notifier.events.borrow().is_empty());
}

#[gpui_kit::test]
fn attention_seule_activation_explicite_autorise_la_premiere_demande(cx: &mut TestAppContext) {
    let store = setup(cx);
    let notifier = Deferred::install(&store, cx);
    notifier.answer(NotifyPermission::NotDetermined, false, cx);
    store.update(cx, |a, cx| {
        let profile = a.profile.clone();
        a.edit_profile_settings(profile.as_deref(), |v| v.system = false, cx).unwrap();
        a.edit_profile_settings(profile.as_deref(), |v| v.system = true, cx).unwrap();
    });
    notifier.answer(NotifyPermission::Denied, true, cx);
    store.update(cx, |a, cx| {
        let profile = a.profile.clone();
        a.edit_profile_settings(profile.as_deref(), |v| v.decisions = false, cx).unwrap();
        a.wake(cx);
    });
    notifier.answer(NotifyPermission::Denied, false, cx);
    assert!(notifier.checks.borrow().is_empty());
}

#[gpui_kit::test]
fn attention_le_tableau_relit_la_permission_sans_nouvel_evenement(cx: &mut TestAppContext) {
    let store = setup(cx);
    let notifier = Deferred::install(&store, cx);
    notifier.answer(NotifyPermission::Granted, false, cx);
    cx.background_executor.advance_clock(std::time::Duration::from_secs(60));
    cx.run_until_parked();
    notifier.answer(NotifyPermission::Denied, false, cx);
    store.update(cx, |a, _| assert_eq!(a.permission(), NotifyPermission::Denied));
    assert!(notifier.receipts.borrow().is_empty());
}

#[gpui_kit::test]
fn attention_recu_apres_coupure_ne_marque_aucune_livraison(cx: &mut TestAppContext) {
    let store = setup(cx);
    let notifier = Deferred::install(&store, cx);
    question(&store, "q", cx);
    notifier.answer(NotifyPermission::Granted, false, cx);
    let id = store.update(cx, |a, cx| {
        a.agents.update(cx, |s, _| s.connected = false);
        a.items()[0].id.clone()
    });
    notifier.receipt(true, cx);
    assert_eq!(notifier.withdrawn.borrow().as_slice(), std::slice::from_ref(&id));
    assert!(notifier.events.borrow().is_empty());
    store.update(cx, |a, _| {
        assert_eq!(a.file.as_ref().unwrap().entries[&id].via, Some(Delivery::Withheld));
    });
}
