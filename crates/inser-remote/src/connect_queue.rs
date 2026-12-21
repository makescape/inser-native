//! Briques pures des connexions SSH multiples (features/remote/connectQueue.ts), testées seules :
//!
//! - `Inflight` : une seule tentative par cible. Deux dossiers sur le même hôte (restauration,
//!   ajout, reconnexion) partagent la même tentative (AC-3.2, AC-3.6).
//! - `AuthQueue` : les connexions partent en parallèle, mais un seul dialogue (empreinte d'hôte,
//!   phrase de passe, mot de passe) est montré à la fois. Une tentative qui doit demander quelque
//!   chose attend son tour ; elle garde la main jusqu'à la fin de son dialogue, puis la rend au
//!   suivant, dans l'ordre d'arrivée.
//!
//! Tout vit sur le fil de l'interface (`Rc`), sans exécuteur particulier.

use inser_core::i18n::tr;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::rc::{Rc, Weak};

use futures::FutureExt;
use futures::channel::oneshot;
use futures::future::{LocalBoxFuture, Shared};

/// Clé de déduplication d'une cible : hôte (ou alias), utilisateur, port. L'hôte est comparé
/// sans casse ni espaces autour, comme le résout le Rust.
pub fn target_key(host: &str, user: Option<&str>, port: Option<u16>) -> String {
    format!(
        "{}|{}|{}",
        host.trim().to_lowercase(),
        user.unwrap_or(""),
        port.map(|p| p.to_string()).unwrap_or_default()
    )
}

/// Tentatives en cours, partagées par clé.
pub struct Inflight<T: Clone + 'static> {
    running: Rc<RefCell<HashMap<String, Shared<LocalBoxFuture<'static, T>>>>>,
}

impl<T: Clone + 'static> Default for Inflight<T> {
    fn default() -> Self {
        Self { running: Rc::default() }
    }
}

impl<T: Clone + 'static> Clone for Inflight<T> {
    fn clone(&self) -> Self {
        Self { running: self.running.clone() }
    }
}

impl<T: Clone + 'static> Inflight<T> {
    /// Lance `start`, ou rend la tentative déjà en cours pour `key`. La clé est libérée à
    /// l'issue (réussite ou échec) : l'appel suivant repart à neuf.
    pub fn run<F, Fut>(&self, key: &str, start: F) -> Shared<LocalBoxFuture<'static, T>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T> + 'static,
    {
        if let Some(current) = self.running.borrow().get(key) {
            return current.clone();
        }
        let running = Rc::downgrade(&self.running);
        let owned = key.to_string();
        let fut = start();
        let shared = async move {
            let value = fut.await;
            if let Some(running) = running.upgrade() {
                running.borrow_mut().remove(&owned);
            }
            value
        }
        .boxed_local()
        .shared();
        self.running.borrow_mut().insert(key.to_string(), shared.clone());
        shared
    }

    pub fn has(&self, key: &str) -> bool {
        self.running.borrow().contains_key(key)
    }
}

/// Erreur rendue à une demande retirée de la file avant son tour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Abandoned;

impl std::fmt::Display for Abandoned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr("Authentication request canceled", "Demande d'authentification abandonnée"))
    }
}

type OnChange = Box<dyn Fn(Option<u64>)>;

#[derive(Default)]
struct QueueState {
    holder: Option<u64>,
    waiting: VecDeque<(u64, oneshot::Sender<Turn>)>,
    seq: u64,
}

struct QueueInner {
    state: RefCell<QueueState>,
    /// Prévenu à chaque changement de détenteur (`None` : plus personne).
    on_change: RefCell<Option<OnChange>>,
}

/// File d'attente des dialogues d'authentification : un détenteur à la fois.
#[derive(Clone)]
pub struct AuthQueue(Rc<QueueInner>);

impl Default for AuthQueue {
    fn default() -> Self {
        Self(Rc::new(QueueInner { state: RefCell::default(), on_change: RefCell::new(None) }))
    }
}

/// Tour obtenu dans la file : `release` le rend (sans effet la seconde fois).
pub struct Turn {
    pub id: u64,
    queue: Weak<QueueInner>,
    released: Cell<bool>,
}

impl Turn {
    pub fn release(&self) {
        if self.released.replace(true) {
            return;
        }
        if let Some(queue) = self.queue.upgrade() {
            AuthQueue(queue).release_holder(self.id);
        }
    }
}

impl std::fmt::Debug for Turn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Turn").field("id", &self.id).finish()
    }
}

/// Demande de tour : `id` l'identifie (pour `abandon`), `turn` se résout à son tour.
pub struct Request {
    pub id: u64,
    pub turn: LocalBoxFuture<'static, Result<Turn, Abandoned>>,
}

impl AuthQueue {
    pub fn set_on_change(&self, f: impl Fn(Option<u64>) + 'static) {
        *self.0.on_change.borrow_mut() = Some(Box::new(f));
    }

    /// Détenteur actuel (celui dont le dialogue est montré).
    pub fn holder(&self) -> Option<u64> {
        self.0.state.borrow().holder
    }

    /// Demandes en attente derrière le détenteur.
    pub fn pending(&self) -> usize {
        self.0.state.borrow().waiting.len()
    }

    pub fn request(&self) -> Request {
        let (tx, rx) = oneshot::channel();
        let id = {
            let mut s = self.0.state.borrow_mut();
            s.seq += 1;
            let id = s.seq;
            s.waiting.push_back((id, tx));
            id
        };
        self.next();
        Request { id, turn: async move { rx.await.map_err(|_| Abandoned) }.boxed_local() }
    }

    /// Raccourci : attend son tour.
    pub fn acquire(&self) -> LocalBoxFuture<'static, Result<Turn, Abandoned>> {
        self.request().turn
    }

    /// Retire une demande : en attente, elle échoue (`Abandoned`) ; détentrice, elle rend la
    /// main. Sans effet si elle est déjà passée.
    pub fn abandon(&self, id: u64) {
        if self.holder() == Some(id) {
            self.release_holder(id);
            return;
        }
        let removed = {
            let mut s = self.0.state.borrow_mut();
            let index = s.waiting.iter().position(|(w, _)| *w == id);
            index.and_then(|i| s.waiting.remove(i))
        };
        // Le canal fermé rend `Abandoned` à la demande.
        drop(removed);
    }

    fn release_holder(&self, id: u64) {
        {
            let mut s = self.0.state.borrow_mut();
            if s.holder != Some(id) {
                return;
            }
            s.holder = None;
        }
        self.next();
        if self.holder().is_none() {
            self.notify(None);
        }
    }

    fn notify(&self, holder: Option<u64>) {
        if let Some(f) = self.0.on_change.borrow().as_ref() {
            f(holder);
        }
    }

    fn next(&self) {
        loop {
            let waiter = {
                let mut s = self.0.state.borrow_mut();
                if s.holder.is_some() {
                    return;
                }
                let Some(waiter) = s.waiting.pop_front() else {
                    return;
                };
                s.holder = Some(waiter.0);
                waiter
            };
            let (id, tx) = waiter;
            self.notify(Some(id));
            let turn = Turn { id, queue: Rc::downgrade(&self.0), released: Cell::new(false) };
            match tx.send(turn) {
                Ok(()) => return,
                // Demande lâchée entre-temps : la main passe au suivant.
                Err(turn) => {
                    turn.released.set(true);
                    self.0.state.borrow_mut().holder = None;
                }
            }
        }
    }
}

/// Ce que l'abandon d'office regarde d'une tentative en cours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct AttemptInfo {
    /// Demandée (ou rejointe) par l'utilisateur : jamais abandonnée d'office.
    pub interactive: bool,
    pub abandoned: bool,
}

/// Tentatives à abandonner : silencieuses (montage d'un dossier), pas déjà abandonnées, et dont
/// la cible ne sert plus à aucun dossier (`wanted` : clés `target_key` des dossiers SSH).
pub fn stale_attempts<'a>(
    attempts: impl IntoIterator<Item = (&'a String, AttemptInfo)>,
    wanted: &std::collections::HashSet<String>,
) -> Vec<String> {
    attempts
        .into_iter()
        .filter(|(key, a)| !a.interactive && !a.abandoned && !wanted.contains(*key))
        .map(|(key, _)| key.clone())
        .collect()
}

/// Issue d'une connexion, vue de la file.
pub trait OutcomeKind {
    fn is_error(&self) -> bool;
}

impl OutcomeKind for inser_ui::hooks::ConnectOutcome {
    fn is_error(&self) -> bool {
        matches!(self, inser_ui::hooks::ConnectOutcome::Error(_))
    }
}

/// Une demande interactive qui a rejoint une tentative silencieuse refait sa propre tentative
/// si celle-ci a échoué (l'utilisateur n'a vu ni l'erreur ni « Réessayer ») ; pas si elle a
/// abouti, ni si l'utilisateur a annulé un de ses dialogues.
pub fn needs_interactive_retry(outcome: &impl OutcomeKind) -> bool {
    outcome.is_error()
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::executor::LocalPool;
    use futures::task::LocalSpawnExt;
    use inser_ui::hooks::ConnectOutcome;
    use std::collections::HashSet;

    /// Valeur résolue à la main.
    fn deferred<T>() -> (oneshot::Sender<T>, LocalBoxFuture<'static, T>)
    where
        T: 'static,
    {
        let (tx, rx) = oneshot::channel();
        (tx, async move { rx.await.expect("résolu") }.boxed_local())
    }

    #[test]
    fn cle_meme_hote_utilisateur_et_port() {
        assert_eq!(target_key("vps", Some("deploy"), Some(22)), target_key(" VPS ", Some("deploy"), Some(22)));
        assert_eq!(target_key("vps", None, None), target_key("vps", None, None));
        assert_ne!(target_key("vps", Some("deploy"), None), target_key("vps", Some("root"), None));
        assert_ne!(target_key("vps", None, Some(22)), target_key("vps", None, Some(2222)));
    }

    #[test]
    fn inflight_deux_demandes_une_seule_tentative() {
        let mut pool = LocalPool::new();
        let inflight = Inflight::<String>::default();
        let (tx, gate) = deferred::<String>();
        let starts = Rc::new(Cell::new(0));
        let gate = Rc::new(RefCell::new(Some(gate)));
        let start = || {
            starts.set(starts.get() + 1);
            gate.borrow_mut().take().expect("une seule fois")
        };
        let a = inflight.run("vps", start);
        let b = inflight.run("vps", || -> LocalBoxFuture<'static, String> { unreachable!() });
        assert!(inflight.has("vps"));
        tx.send("ssh:deploy@vps:22".into()).unwrap();
        let (a, b) = pool.run_until(futures::future::join(a, b));
        assert_eq!((a.as_str(), b.as_str()), ("ssh:deploy@vps:22", "ssh:deploy@vps:22"));
        assert_eq!(starts.get(), 1);
        assert!(!inflight.has("vps"));
    }

    #[test]
    fn inflight_cibles_differentes_en_parallele() {
        let mut pool = LocalPool::new();
        let inflight = Inflight::<String>::default();
        let order = Rc::new(RefCell::new(Vec::new()));
        let (tx_vps, vps) = deferred::<String>();
        let (tx_nas, nas) = deferred::<String>();
        let o = order.clone();
        let a = inflight.run("vps", move || {
            o.borrow_mut().push("vps");
            vps
        });
        let o = order.clone();
        let b = inflight.run("nas", move || {
            o.borrow_mut().push("nas");
            nas
        });
        assert_eq!(*order.borrow(), vec!["vps", "nas"]);
        tx_nas.send("nas".into()).unwrap();
        assert_eq!(pool.run_until(b), "nas");
        tx_vps.send("vps".into()).unwrap();
        assert_eq!(pool.run_until(a), "vps");
    }

    #[test]
    fn inflight_cle_liberee_apres_un_echec() {
        let mut pool = LocalPool::new();
        let inflight = Inflight::<Result<String, String>>::default();
        let failing = inflight.run("vps", || async { Err("injoignable".to_string()) });
        assert_eq!(pool.run_until(failing), Err("injoignable".to_string()));
        assert!(!inflight.has("vps"));
        let ok = inflight.run("vps", || async { Ok("ok".to_string()) });
        assert_eq!(pool.run_until(ok), Ok("ok".to_string()));
    }

    #[test]
    fn file_un_seul_detenteur_dans_l_ordre_d_arrivee() {
        let mut pool = LocalPool::new();
        let queue = AuthQueue::default();
        let holders = Rc::new(RefCell::new(Vec::new()));
        let h = holders.clone();
        queue.set_on_change(move |holder| h.borrow_mut().push(holder));
        let order = Rc::new(RefCell::new(Vec::new()));

        let first = pool.run_until(queue.acquire()).unwrap();
        let second: Rc<RefCell<Option<Turn>>> = Rc::default();
        let third: Rc<RefCell<Option<Turn>>> = Rc::default();
        for slot in [second.clone(), third.clone()] {
            let turn = queue.acquire();
            let order = order.clone();
            pool.spawner()
                .spawn_local(async move {
                    let t = turn.await.unwrap();
                    order.borrow_mut().push(t.id);
                    *slot.borrow_mut() = Some(t);
                })
                .unwrap();
        }
        pool.run_until_stalled();
        assert_eq!(queue.holder(), Some(first.id));
        assert_eq!(queue.pending(), 2);
        assert!(order.borrow().is_empty());

        first.release();
        pool.run_until_stalled();
        let t2 = second.borrow_mut().take().unwrap();
        assert_eq!(queue.holder(), Some(t2.id));
        assert_eq!(*order.borrow(), vec![t2.id]);

        t2.release();
        pool.run_until_stalled();
        let t3 = third.borrow_mut().take().unwrap();
        t3.release();
        assert_eq!(*order.borrow(), vec![t2.id, t3.id]);
        assert_eq!(queue.holder(), None);
        assert_eq!(*holders.borrow(), vec![Some(first.id), Some(t2.id), Some(t3.id), None]);
    }

    #[test]
    fn file_rendre_deux_fois_la_main_est_sans_effet() {
        let mut pool = LocalPool::new();
        let queue = AuthQueue::default();
        let first = pool.run_until(queue.acquire()).unwrap();
        let second = queue.acquire();
        first.release();
        let t2 = pool.run_until(second).unwrap();
        // Un second release du premier ne doit pas déposséder le second.
        first.release();
        assert_eq!(queue.holder(), Some(t2.id));
        t2.release();
        assert_eq!(queue.holder(), None);
    }

    #[test]
    fn file_demande_abandonnee_avant_son_tour() {
        let mut pool = LocalPool::new();
        let queue = AuthQueue::default();
        let first = pool.run_until(queue.acquire()).unwrap();
        let dropped = queue.request();
        let kept = queue.request();
        queue.abandon(dropped.id);
        assert_eq!(pool.run_until(dropped.turn).unwrap_err(), Abandoned);
        first.release();
        let turn = pool.run_until(kept.turn).unwrap();
        assert_eq!(turn.id, kept.id);
        assert_eq!(queue.holder(), Some(kept.id));
    }

    #[test]
    fn file_abandonner_le_detenteur_passe_la_main() {
        let mut pool = LocalPool::new();
        let queue = AuthQueue::default();
        let first = queue.request();
        let first_id = first.id;
        let _t1 = pool.run_until(first.turn).unwrap();
        let second = queue.request();
        let second_id = second.id;
        queue.abandon(first_id);
        assert_eq!(pool.run_until(second.turn).unwrap().id, second_id);
        queue.abandon(second_id);
        assert_eq!(queue.holder(), None);
        // Abandonner une demande déjà passée ne fait rien.
        queue.abandon(first_id);
        assert_eq!(queue.holder(), None);
    }

    #[test]
    fn file_et_dedup_deux_dossiers_un_dialogue_l_autre_hote_attend() {
        // Scénario AC-3.2 : vps (×2 dossiers) et nas demandent tous deux un mot de passe.
        let mut pool = LocalPool::new();
        let inflight = Inflight::<String>::default();
        let queue = AuthQueue::default();
        let shown = Rc::new(RefCell::new(Vec::<String>::new()));
        let answers: Rc<RefCell<HashMap<String, oneshot::Sender<String>>>> = Rc::default();
        let connect = |host: &'static str| {
            let queue = queue.clone();
            let shown = shown.clone();
            let answers = answers.clone();
            inflight.run(host, move || async move {
                let turn = queue.acquire().await.unwrap();
                shown.borrow_mut().push(host.to_string());
                let (tx, rx) = oneshot::channel();
                answers.borrow_mut().insert(host.to_string(), tx);
                let answer = rx.await.unwrap();
                turn.release();
                format!("{host}:{answer}")
            })
        };
        let results: Rc<RefCell<Vec<String>>> = Rc::default();
        for fut in [connect("vps"), connect("vps"), connect("nas")] {
            let results = results.clone();
            pool.spawner()
                .spawn_local(async move {
                    let value = fut.await;
                    results.borrow_mut().push(value);
                })
                .unwrap();
        }
        pool.run_until_stalled();
        assert_eq!(*shown.borrow(), vec!["vps"]);
        answers.borrow_mut().remove("vps").unwrap().send("ok".into()).unwrap();
        pool.run_until_stalled();
        assert_eq!(*results.borrow(), vec!["vps:ok", "vps:ok"]);
        assert_eq!(*shown.borrow(), vec!["vps", "nas"]);
        answers.borrow_mut().remove("nas").unwrap().send("ok".into()).unwrap();
        pool.run_until_stalled();
        assert_eq!(results.borrow().last().map(String::as_str), Some("nas:ok"));
    }

    #[test]
    fn tentatives_silencieuses_sans_dossier_abandonnees() {
        let attempts: Vec<(String, AttemptInfo)> = vec![
            ("vps|deploy|22".into(), AttemptInfo { interactive: false, abandoned: false }),
            ("nas|root|22".into(), AttemptInfo { interactive: false, abandoned: false }),
            ("old|u|22".into(), AttemptInfo { interactive: false, abandoned: true }),
            ("picker|u|22".into(), AttemptInfo { interactive: true, abandoned: false }),
        ];
        let iter = || attempts.iter().map(|(k, a)| (k, *a));
        // Le nouveau workspace n'a plus que vps : nas part, pas la connexion demandée par l'utilisateur.
        let wanted: HashSet<String> = ["vps|deploy|22".to_string()].into();
        assert_eq!(stale_attempts(iter(), &wanted), vec!["nas|root|22"]);
        assert_eq!(stale_attempts(iter(), &HashSet::new()), vec!["vps|deploy|22", "nas|root|22"]);
    }

    #[test]
    fn demande_interactive_greffee_refait_sa_tentative_apres_un_echec() {
        assert!(needs_interactive_retry(&ConnectOutcome::Error("Hôte injoignable".into())));
        assert!(!needs_interactive_retry(&ConnectOutcome::Connected { machine: "ssh:deploy@vps:22".into() }));
        assert!(!needs_interactive_retry(&ConnectOutcome::Cancelled));
    }
}
