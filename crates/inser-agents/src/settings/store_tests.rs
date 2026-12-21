//! Tests des lectures des réglages qui passent par le store et le harness (`useJournal`,
//! `useUsageActivity`, `sessionLink`), sur un faux transport : un journal de 250 événements,
//! `harness_activity` absent ou présent, `local_activity`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures::FutureExt;
use gpui_kit::{AppContext, Entity, TestAppContext};
use serde_json::{Value, json};

use crate::catalog::CatalogEntry;
use crate::harness::*;
use crate::persist::Storage;
use crate::review::tabs::{ReviewTab, ReviewTabs, active_tab};
use crate::store::{AgentsStore, View};

use super::journal::{JOURNAL_PAGE, JournalFilter, JournalPages, keep_older};
use super::journal_turns::{Grouping, JOURNAL_FILL, JournalItem, JournalView, TurnState, fill_need, journal_items, turn_name};
use super::session_link::{open_task, task_info};
use super::usage_activity_store::UsageActivityStore;

const MAIN: &str = "desk-1795940000000-aaaaaa";
const SIDE: &str = "desk-1795941000000-bbbbbb";

/// Les lectures du journal reçues : (`beforeSeq`, `limit` demandé).
type Reads = Arc<std::sync::Mutex<Vec<(Option<i64>, u32)>>>;

/// Un faux harness : le journal (le plus récent d'abord), et des réponses réglables.
struct Fake {
    events: Vec<JournalEvent>,
    /// Événements écrits depuis l'ouverture de la page, du plus récent au plus ancien.
    recent: Arc<std::sync::Mutex<Vec<JournalEvent>>>,
    journal_missing: bool,
    activity_missing: bool,
    local_calls: Arc<AtomicUsize>,
    /// Lectures de `harness_journal` reçues.
    journal_calls: Arc<AtomicUsize>,
    /// La lecture de ce rang (à partir de 1) échoue une fois.
    journal_fails_at: Option<usize>,
    /// Réponses à retenir, par rang de lecture, jusqu'au signal du test.
    held: std::sync::Mutex<std::collections::HashMap<usize, futures::channel::oneshot::Receiver<()>>>,
    /// Une session masquée après coup, comme une tâche préparée du noyau (`reads.rs`) : ses
    /// événements sont retirés de la page déjà coupée, qui revient plus courte.
    hidden: Option<&'static str>,
    /// Le plafond du noyau sur `limit` (500 sans `kinds`, `rpc.rs`).
    cap: Option<u32>,
    /// Les lectures reçues : (`beforeSeq`, `limit` demandé).
    reads: Reads,
}

impl Fake {
    fn new() -> Self {
        let events = (0..250)
            .rev()
            .map(|seq| JournalEvent {
                seq,
                ts_ms: 0,
                task_id: if seq % 2 == 0 { MAIN.into() } else { SIDE.into() },
                turn: Some(1),
                kind: "turn.started".into(),
                payload: Default::default(),
            })
            .collect();
        Self { events, recent: Arc::default(), journal_missing: false, activity_missing: false, local_calls: Arc::default(), journal_calls: Arc::default(), journal_fails_at: None, held: Default::default(), hidden: None, cap: None, reads: Arc::default() }
    }

    /// `n` événements, le plus récent d'abord, en tours de `per_turn` événements d'une session.
    fn long_turns(n: i64, per_turn: i64) -> Self {
        let events = (0..n)
            .rev()
            .map(|seq| JournalEvent {
                seq,
                ts_ms: 0,
                task_id: MAIN.into(),
                turn: Some(seq / per_turn + 1),
                kind: if seq % per_turn == 0 { "turn.started".into() } else { "kernel.output".into() },
                payload: Default::default(),
            })
            .collect();
        Self { events, ..Self::new() }
    }

    fn journal(&self, call: JournalCall) -> Value {
        self.reads.lock().unwrap().push((call.before_seq, call.limit));
        let limit = self.cap.map_or(call.limit, |c| call.limit.min(c));
        let recent = self.recent.lock().unwrap();
        let page: Vec<&JournalEvent> = recent
            .iter()
            .chain(&self.events)
            .filter(|e| call.task_id.as_ref().is_none_or(|t| &e.task_id == t))
            .filter(|e| call.before_seq.is_none_or(|b| e.seq < b))
            .take(limit as usize)
            .filter(|e| self.hidden.is_none_or(|h| e.task_id != h))
            .collect();
        serde_json::to_value(page).unwrap_or(Value::Null)
    }
}

impl HarnessTransport for Fake {
    fn call(&self, method: &str, params: Value) -> HarnessFuture<Value> {
        let result = match method {
            "harness_journal" if self.journal_missing => Err("méthode inconnue : harness_journal".to_string()),
            "harness_journal" => {
                let n = self.journal_calls.fetch_add(1, Ordering::SeqCst) + 1;
                if self.journal_fails_at == Some(n) {
                    Err("connexion coupée".to_string())
                } else {
                    let page = serde_json::from_value(params).map(|c| self.journal(c)).map_err(|e| e.to_string());
                    if let Some(wait) = self.held.lock().unwrap().remove(&n) {
                        return async move { wait.await.unwrap(); page }.boxed();
                    }
                    page
                }
            }
            "harness_activity" if self.activity_missing => Err("méthode inconnue : harness_activity".to_string()),
            "harness_activity" => Ok(json!([{ "provider": "claude", "tasks": 1, "days": [], "hours": vec![0; 24], "costUsd": null, "costComplete": true }])),
            "local_activity" => {
                self.local_calls.fetch_add(1, Ordering::SeqCst);
                Ok(json!({ "providers": [{ "provider": "codex", "tasks": 2, "slots": [] }], "warnings": ["Claude Code : illisible"] }))
            }
            other => Err(format!("méthode inconnue : {other}")),
        };
        async move { result }.boxed()
    }

    fn subscribe(&self, _sink: EventSink) -> HarnessFuture<Subscription> {
        async { Err("pas d'abonnement".to_string()) }.boxed()
    }
}

fn view(id: &str) -> TaskView {
    TaskView {
        task_id: id.into(),
        repo: "C:/Projets/inser".into(),
        engine: "claude".into(),
        account: None,
        instance: "claude".into(),
        isolation: None,
        state: TaskState::Idle,
        error: None,
    }
}

/// Le store global, connecté (sans abonnement), et le faux harness comme client.
fn setup(cx: &mut TestAppContext, fake: Fake) -> Entity<AgentsStore> {
    cx.update(|cx| {
        crate::persist::set_storage(cx, Storage::memory());
        crate::compose::storage::set_local_store(cx, crate::compose::storage::LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(fake)));
        let mut s = AgentsStore::empty();
        s.connected = true;
        s.tasks.insert(MAIN.into(), view(MAIN));
        s.tasks.insert(SIDE.into(), view(SIDE));
        s.catalog.insert(MAIN.into(), CatalogEntry { title: Some("Filtre des sessions".into()), ..Default::default() });
        s.catalog.insert(SIDE.into(), CatalogEntry { side: Some(MAIN.into()), ..Default::default() });
        let store = cx.new(|_| s);
        AgentsStore::set_global(cx, store.clone());
        store
    })
}

/// followPages : « journal : 100 à la fois du plus récent, « Plus ancien », filtre par session ».
#[gpui_kit::test]
fn journal_par_pages(cx: &mut TestAppContext) {
    setup(cx, Fake::new());
    let journal = cx.new(|cx| JournalPages::new(JournalFilter::default(), cx));
    cx.run_until_parked();
    journal.read_with(cx, |j, _| {
        let events = j.events.as_ref().unwrap();
        assert_eq!(events.len(), 100);
        assert_eq!(events[0].seq, 249);
        assert!(j.more && j.shows_older() && !j.loading);
    });
    journal.update(cx, |j, cx| j.load_older(cx).detach());
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert_eq!(j.events.as_ref().unwrap().len(), 200));
    journal.update(cx, |j, cx| j.load_older(cx).detach());
    cx.run_until_parked();
    journal.read_with(cx, |j, _| {
        assert_eq!(j.events.as_ref().unwrap().len(), 250);
        assert!(!j.more && !j.shows_older());
    });
    // Filtre sur une session : seulement ses événements, depuis la première page.
    journal.update(cx, |j, cx| j.set_filter(JournalFilter { kind: None, task_id: Some(MAIN.into()) }, cx));
    cx.run_until_parked();
    journal.read_with(cx, |j, _| {
        let events = j.events.as_ref().unwrap();
        assert_eq!(events.len(), 100);
        assert!(events.iter().all(|e| e.task_id == MAIN));
    });
}

/// Ce que la vue a pu voir à chaque changement : le nombre d'événements montrés, leur
/// révision, et si une lecture est en cours.
type Seen = Arc<std::sync::Mutex<Vec<(usize, u64, bool)>>>;

fn watch(cx: &mut TestAppContext, journal: &Entity<JournalPages>) -> (Seen, gpui_kit::Subscription) {
    let seen: Seen = Arc::default();
    let log = seen.clone();
    let sub = cx.update(|cx| {
        cx.observe(journal, move |j, cx| {
            let j = j.read(cx);
            log.lock().unwrap().push((j.events.as_ref().map_or(0, Vec::len), j.revision, j.reading()));
        })
    });
    (seen, sub)
}

/// JRN-A01/A02 · la page « Journal » lit 500 événements par page ; une lecture qui laisse un
/// tour sans son début, ou donne trop peu de lignes, en lit d'autres, au plus
/// `extra_pages` de plus (2 000 événements par geste), et « Plus ancien » fait de même.
#[gpui_kit::test]
fn journal_lecture_d_appoint(cx: &mut TestAppContext) {
    let fake = Fake::long_turns(9000, 1000);
    let calls = fake.journal_calls.clone();
    setup(cx, fake);
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    let bound = 1 + JOURNAL_FILL.extra_pages as usize;
    journal.read_with(cx, |j, _| {
        let events = j.events.as_ref().unwrap();
        assert_eq!((j.page(), events.len()), (500, bound * 500));
        assert!(events.windows(2).all(|w| w[0].seq == w[1].seq + 1), "ni trou ni doublon");
        assert!(j.more && j.shows_older() && !j.reading());
    });
    assert_eq!(calls.load(Ordering::SeqCst), bound, "borné");
    journal.update(cx, |j, cx| j.load_older(cx).detach());
    cx.run_until_parked();
    journal.read_with(cx, |j, _| {
        let events = j.events.as_ref().unwrap();
        assert_eq!(events.len(), 2 * bound * 500);
        assert!(events.windows(2).all(|w| w[0].seq == w[1].seq + 1), "ni trou ni doublon");
        assert!(j.more && !j.older);
    });
    assert_eq!(calls.load(Ordering::SeqCst), 2 * bound);
}

/// JRN-A02 · point 4 · un tour de 2 000 événements : la première page le montre et dit qu'il
/// est en lecture ; la même lecture va jusqu'à son début (consigne, durée), sans geste.
#[gpui_kit::test]
fn journal_tour_de_deux_mille(cx: &mut TestAppContext) {
    let fake = Fake::long_turns(2000, 2000);
    let calls = fake.journal_calls.clone();
    setup(cx, fake);
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    let (seen, _sub) = watch(cx, &journal);
    cx.run_until_parked();
    journal.read_with(cx, |j, _| {
        let events = j.events.as_ref().unwrap();
        assert_eq!(events.len(), 2000);
        assert!(!fill_need(events).cut, "le début du tour est lu");
    });
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    let seen = seen.lock().unwrap().clone();
    assert!(seen.iter().any(|s| s.0 == 500 && s.2), "la première page montrée pendant la lecture : {seen:?}");
    assert!(seen.iter().filter(|s| s.0 < 2000).all(|s| s.2), "tant que le début manque, la lecture est en cours : {seen:?}");
    // Le seul geste pour la suite : « Plus ancien », qui prouve la fin.
    journal.update(cx, |j, cx| j.load_older(cx).detach());
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert!(!j.more && !j.shows_older() && j.events.as_ref().unwrap().len() == 2000));
}

/// JRN-A02 · point 5 · pendant une relecture, la liste montrée reste jusqu'à la réponse
/// complète, puis est remplacée d'un coup (une seule révision).
#[gpui_kit::test]
fn journal_relecture_gardee(cx: &mut TestAppContext) {
    setup(cx, Fake::long_turns(9000, 1000));
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    let revision = journal.read_with(cx, |j, _| j.revision);
    let (seen, _sub) = watch(cx, &journal);
    journal.update(cx, |j, cx| j.reload(cx).detach());
    cx.run_until_parked();
    let seen = seen.lock().unwrap().clone();
    assert!(seen.len() >= 4, "{seen:?}");
    assert!(seen.iter().all(|s| s.0 == 2000), "les lignes montrées restent : {seen:?}");
    assert_eq!(seen.last().map(|s| (s.1, s.2)), Some((revision + 1, false)), "remplacée d'un coup : {seen:?}");
    assert!(seen[..seen.len() - 1].iter().all(|s| s.1 == revision && s.2), "{seen:?}");
}

/// JRN-A02 · point 5 · « Plus ancien » est sans effet pendant une relecture (pas deux lectures
/// sur la même génération).
#[gpui_kit::test]
fn journal_plus_ancien_pendant_une_lecture(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let calls = fake.journal_calls.clone();
    setup(cx, fake);
    let journal = cx.new(|cx| JournalPages::new(JournalFilter::default(), cx));
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    journal.update(cx, |j, cx| {
        j.reload(cx).detach();
        assert!(j.reading());
        j.load_older(cx).detach();
        assert!(!j.older, "« Plus ancien » attend");
    });
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 2, "la relecture seule");
    journal.read_with(cx, |j, _| {
        let events = j.events.as_ref().unwrap();
        assert_eq!(events.len(), 100);
        assert!(events.windows(2).all(|w| w[0].seq == w[1].seq + 1));
    });
}

/// JRN-A02 · point 7 · page « Journal » : une page plus courte que demandé (le noyau masque
/// une tâche préparée) ne prouve pas la fin : la suite est sondée, et seule une page sans rien
/// de nouveau la prouve. (JRN-A03 : la sonde ne concerne que le Journal.)
#[gpui_kit::test]
fn journal_page_courte_ne_prouve_pas_la_fin(cx: &mut TestAppContext) {
    let mut fake = Fake { hidden: Some(SIDE), cap: Some(500), ..Fake::new() };
    fake.events = (0..1200)
        .rev()
        .map(|seq| JournalEvent { seq, ts_ms: 0, task_id: if seq % 2 == 0 { MAIN.into() } else { SIDE.into() }, turn: Some(1), kind: "turn.started".into(), payload: Default::default() })
        .collect();
    let calls = fake.journal_calls.clone();
    setup(cx, fake);
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    journal.read_with(cx, |j, _| {
        assert_eq!(j.events.as_ref().unwrap().len(), 500, "250 de la page courte, 250 de la sonde");
        assert!(j.more && j.shows_older());
    });
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    journal.update(cx, |j, cx| j.load_older(cx).detach());
    cx.run_until_parked();
    journal.read_with(cx, |j, _| {
        let events = j.events.as_ref().unwrap();
        assert_eq!(events.len(), 600, "tous les événements de la session visible");
        assert!(events.iter().all(|e| e.task_id == MAIN) && events.windows(2).all(|w| w[0].seq == w[1].seq + 2));
        assert!(!j.more && !j.shows_older(), "la page vide prouve la fin");
    });
    assert_eq!(calls.load(Ordering::SeqCst), 4, "100 de la page courte, puis la sonde vide");
}

/// JRN-A02 · point 7 · deux événements de même `seq` coupés à la frontière d'une page (Bash) :
/// ni perdus ni doublés.
#[gpui_kit::test]
fn journal_meme_seq_a_la_frontiere(cx: &mut TestAppContext) {
    let mut fake = Fake::new();
    let tie = JournalEvent { seq: 150, ts_ms: 0, task_id: MAIN.into(), turn: None, kind: "task.model_selected".into(), payload: Default::default() };
    assert_eq!(fake.events[99].seq, 150);
    fake.events.insert(100, tie.clone());
    // Bash donne le même `seq` à deux événements ; le noyau, jamais.
    let store = setup(cx, fake);
    store.update(cx, |s, _| s.bash = true);
    let journal = cx.new(|cx| JournalPages::new(JournalFilter::default(), cx));
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert_eq!(j.events.as_ref().unwrap().last().map(|e| e.seq), Some(150)));
    for _ in 0..3 {
        journal.update(cx, |j, cx| j.load_older(cx).detach());
        cx.run_until_parked();
    }
    journal.read_with(cx, |j, _| {
        let events = j.events.as_ref().unwrap();
        assert_eq!(events.len(), 251);
        assert_eq!(events.iter().filter(|e| e.seq == 150).count(), 2);
        assert!(events.contains(&tie));
        let keys: std::collections::HashSet<(i64, &str)> = events.iter().map(|e| (e.seq, e.kind.as_str())).collect();
        assert_eq!(keys.len(), 251, "aucun doublon");
        assert!(!j.more);
    });
}

/// JRN-A03 · point 4 · le noyau plafonne `limit` à 500 et ne répète jamais un `seq` : son
/// curseur reste strict (`beforeSeq` = le dernier `seq` lu, 500 demandés), et un tour de 2 000
/// événements se lit en quatre lectures.
#[gpui_kit::test]
fn journal_curseur_strict_du_noyau(cx: &mut TestAppContext) {
    let fake = Fake { cap: Some(500), ..Fake::long_turns(2000, 2000) };
    let (calls, reads) = (fake.journal_calls.clone(), fake.reads.clone());
    setup(cx, fake);
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    journal.read_with(cx, |j, _| {
        let events = j.events.as_ref().unwrap();
        assert_eq!(events.len(), 2000);
        assert!(!fill_need(events).cut, "le début du tour est lu");
    });
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert_eq!(*reads.lock().unwrap(), [(None, 500), (Some(1500), 500), (Some(1000), 500), (Some(500), 500)]);
}

/// JRN-A03 · point 4 · Bash répète un `seq` : sa page suivante le relit (`beforeSeq` = `seq` + 1,
/// les événements de ce `seq` demandés en plus).
#[gpui_kit::test]
fn journal_chevauchement_bash(cx: &mut TestAppContext) {
    let fake = Fake::long_turns(2000, 2000);
    let reads = fake.reads.clone();
    let store = setup(cx, fake);
    store.update(cx, |s, _| s.bash = true);
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert_eq!(j.events.as_ref().unwrap().len(), 2000));
    assert_eq!(reads.lock().unwrap()[..2], [(None, 500), (Some(1501), 501)]);
}

/// JRN-A03 · point 4 · Approbations, 199 décisions : 100, puis 99, et plus de « Plus ancien »
/// (une page courte y prouve la fin, comme avant le Journal par tours) ; pas de sonde.
#[gpui_kit::test]
fn approbations_cent_quatre_vingt_dix_neuf(cx: &mut TestAppContext) {
    for bash in [false, true] {
        let fake = Fake { cap: (!bash).then_some(500), ..Fake::long_turns(199, 1) };
        let (calls, reads) = (fake.journal_calls.clone(), fake.reads.clone());
        let store = setup(cx, fake);
        store.update(cx, |s, _| s.bash = bash);
        let journal = cx.new(|cx| JournalPages::new(JournalFilter::kind("permission.decided"), cx));
        cx.run_until_parked();
        journal.read_with(cx, |j, _| assert!(j.events.as_ref().unwrap().len() == 100 && j.more && j.shows_older()));
        journal.update(cx, |j, cx| j.load_older(cx).detach());
        cx.run_until_parked();
        journal.read_with(cx, |j, _| {
            let events = j.events.as_ref().unwrap();
            assert_eq!(events.len(), 199, "bash : {bash}");
            assert!(events.windows(2).all(|w| w[0].seq == w[1].seq + 1), "ni trou ni doublon");
            assert!(!j.more && !j.shows_older(), "plus de « Plus ancien » après la deuxième page (bash : {bash})");
        });
        assert_eq!(calls.load(Ordering::SeqCst), 2, "pas de sonde (bash : {bash})");
        let second = if bash { (Some(100), 101) } else { (Some(99), 100) };
        assert_eq!(reads.lock().unwrap()[1], second);
    }
}

/// Passe l'état d'une session dans le store, et le dit.
fn set_state(cx: &mut TestAppContext, store: &Entity<AgentsStore>, task: &str, state: TaskState) {
    store.update(cx, |s, cx| {
        s.tasks.get_mut(task).unwrap().state = state;
        s.changed(cx);
    });
}

/// JRN-A03 · point 1 · le store ne connaît pas le numéro du tour actif : quand une session
/// se remet au travail après la lecture (un nouveau tour), la page « Journal » relit la première
/// page, une seule relecture à la fois ; d'ici là, le tour lu n'est pas dit au travail. Un
/// échec ne relance pas ; Approbations ne relit pas.
#[gpui_kit::test]
fn journal_relu_au_changement_de_tour(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (recent, calls) = (fake.recent.clone(), fake.journal_calls.clone());
    let store = setup(cx, fake);
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 2, "la page et sa sonde");
    journal.read_with(cx, |j, _| assert!(!j.turn_changed(MAIN)));
    // Un tour commence : relecture, et d'ici là, le tour lu n'est pas celui de la session.
    set_state(cx, &store, MAIN, TaskState::Running);
    journal.read_with(cx, |j, _| assert!(j.loading && j.turn_changed(MAIN) && !j.turn_changed(SIDE)));
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert!(!j.loading && !j.turn_changed(MAIN)));
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    // Le même tour continue (autre notification) : rien à relire.
    store.update(cx, |s, cx| s.changed(cx));
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    // Deux tours de suite pendant une relecture : une seule à la fois, puis une de plus.
    set_state(cx, &store, MAIN, TaskState::Idle);
    set_state(cx, &store, MAIN, TaskState::Running);
    set_state(cx, &store, MAIN, TaskState::Idle);
    recent.lock().unwrap().push(fact(260, Some(3), "turn.started"));
    set_state(cx, &store, MAIN, TaskState::Running);
    journal.read_with(cx, |j, _| assert!(j.turn_changed(MAIN)));
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 8, "deux relectures complètes (page et sonde), l'une après l'autre");
    journal.read_with(cx, |j, _| assert!(!j.reading() && !j.turn_changed(MAIN)));
    // Approbations : pas de relecture au changement de tour.
    let fake = Fake::new();
    let calls = fake.journal_calls.clone();
    let store = setup(cx, fake);
    let _plain = cx.new(|cx| JournalPages::new(JournalFilter::kind("permission.decided"), cx));
    cx.run_until_parked();
    set_state(cx, &store, MAIN, TaskState::Starting);
    cx.run_until_parked();
    set_state(cx, &store, MAIN, TaskState::Running);
    cx.run_until_parked();
    store.update(cx, |s, cx| s.on_update(message(MAIN, 260, 2), cx));
    cx.run_until_parked();
    set_state(cx, &store, MAIN, TaskState::Idle);
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

/// JRN-A04 · Journal ouvert en cours de tour. Seul l'événement relu donne la fin et la durée.
#[gpui_kit::test]
fn journal_fin_de_tour(cx: &mut TestAppContext) {
    use inser_core::i18n::{Language, with_language};

    for (state, kind, expected) in [
        (TaskState::Idle, "turn.finished", TurnState::Finished),
        (TaskState::Idle, "turn.failed", TurnState::Stopped),
        (TaskState::Failed, "turn.failed", TurnState::Failed),
        (TaskState::Closed, "turn.interrupted", TurnState::Interrupted),
        (TaskState::Idle, "", TurnState::NoEnd),
    ] {
        let start = JournalEvent { seq: 7, ts_ms: 1000, task_id: MAIN.into(), turn: Some(1), kind: "turn.started".into(), payload: Default::default() };
        let mut end = JournalEvent { seq: 13, ts_ms: 10000, kind: kind.into(), ..start.clone() };
        if expected == TurnState::Stopped {
            end.payload.insert("reason".into(), json!("interrupted"));
        }
        let fake = Fake { events: vec![start], ..Fake::new() };
        let (recent, calls) = (fake.recent.clone(), fake.journal_calls.clone());
        let store = setup(cx, fake);
        set_state(cx, &store, MAIN, TaskState::Running);
        let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
        cx.run_until_parked();
        if !kind.is_empty() {
            recent.lock().unwrap().push(end);
        }
        set_state(cx, &store, MAIN, state);
        cx.run_until_parked();
        journal.read_with(cx, |j, _| {
            let grouping = Grouping { headers: false, complete: !j.more, day_of: &|_| None, working: &|_| false };
            let list = journal_items(j.events.as_ref().unwrap(), JournalView::Turns, &grouping);
            let [JournalItem::Turn(turn)] = &list[..] else { panic!("un seul tour attendu") };
            assert_eq!(turn.state, expected);
            assert_eq!(turn.duration_ms, matches!(expected, TurnState::Finished | TurnState::Stopped | TurnState::Failed).then_some(9000));
            if expected == TurnState::Finished {
                let name = |lang| with_language(lang, || turn_name(turn, "17:48:35", j.reading()));
                assert!(name(Language::English).contains("Done · 9 s"));
                assert!(name(Language::French).contains("Terminé · 9 s"));
            }
        });
        assert_eq!(calls.load(Ordering::SeqCst), 4, "ouverture et fin, sonde comprise");
    }
}

/// Même si un tour entier passe pendant « Plus ancien », une seule relecture suit, dans le filtre.
#[gpui_kit::test]
fn journal_fin_pendant_plus_ancien(cx: &mut TestAppContext) {
    let fake = Fake::long_turns(1500, 1);
    let reads = fake.reads.clone();
    let store = setup(cx, fake);
    let filter = JournalFilter { task_id: Some(MAIN.into()), kind: None };
    let journal = cx.new(|cx| JournalPages::with_fill(filter, Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    set_state(cx, &store, SIDE, TaskState::Running);
    set_state(cx, &store, SIDE, TaskState::Failed);
    cx.run_until_parked();
    assert_eq!(reads.lock().unwrap().len(), 1, "aucune lecture pour l'autre session");
    journal.update(cx, |j, cx| j.load_older(cx).detach());
    set_state(cx, &store, MAIN, TaskState::Starting);
    set_state(cx, &store, MAIN, TaskState::Running);
    set_state(cx, &store, MAIN, TaskState::Idle);
    assert_eq!(reads.lock().unwrap().len(), 2, "pas de lecture concurrente");
    cx.run_until_parked();
    assert_eq!(*reads.lock().unwrap(), [(None, 500), (Some(1000), 500), (None, 500)]);
    journal.read_with(cx, |j, _| {
        assert_eq!(j.events.as_ref().unwrap().len(), 1000);
        assert!(j.more && !j.reading() && !j.turn_changed(MAIN));
    });
}

#[gpui_kit::test]
fn journal_fin_en_echec_sans_relance(cx: &mut TestAppContext) {
    let fake = Fake { journal_fails_at: Some(3), ..Fake::new() };
    let (recent, calls) = (fake.recent.clone(), fake.journal_calls.clone());
    let store = setup(cx, fake);
    set_state(cx, &store, MAIN, TaskState::Running);
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    set_state(cx, &store, MAIN, TaskState::Idle);
    cx.run_until_parked();
    store.update(cx, |s, cx| s.changed(cx));
    cx.run_until_parked();
    journal.read_with(cx, |j, _| {
        assert_eq!(j.error.as_deref(), Some("connexion coupée"));
        assert_eq!(j.events.as_ref().unwrap().len(), 250);
        assert!(!j.reading());
    });
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    recent.lock().unwrap().push(fact(260, Some(2), "turn.started"));
    set_state(cx, &store, MAIN, TaskState::Running);
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 5);
    journal.read_with(cx, |j, _| assert!(j.error.is_none() && !j.turn_changed(MAIN)));
}

/// JRN-A06 · Une fin ou un départ en attente de « Plus ancien » ne répare pas sa panne.
#[gpui_kit::test]
fn journal_a06_plus_ancien_en_echec(cx: &mut TestAppContext) {
    for (before, after) in [(TaskState::Running, TaskState::Idle), (TaskState::Idle, TaskState::Running)] {
        let fake = Fake { journal_fails_at: Some(2), ..Fake::long_turns(1500, 1) };
        let (calls, reads) = (fake.journal_calls.clone(), fake.reads.clone());
        let store = setup(cx, fake);
        set_state(cx, &store, MAIN, before);
        let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
        cx.run_until_parked();
        journal.update(cx, |j, cx| j.load_older(cx).detach());
        set_state(cx, &store, MAIN, after);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        cx.run_until_parked();
        store.update(cx, |s, cx| s.changed(cx));
        cx.run_until_parked();
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        journal.read_with(cx, |j, _| {
            assert_eq!(j.older_error.as_deref(), Some("connexion coupée"));
            assert!(j.shows_older() && !j.reading());
        });
        journal.update(cx, |j, cx| j.load_older(cx).detach());
        cx.run_until_parked();
        assert_eq!(*reads.lock().unwrap(), [(None, 500), (None, 500), (Some(1000), 500)]);
        journal.read_with(cx, |j, _| assert!(j.older_error.is_none() && j.events.as_ref().unwrap().len() == 1000));
    }
}

#[gpui_kit::test]
fn journal_a06_appoint_recupere_ou_filtre_remplace(cx: &mut TestAppContext) {
    for filter in [false, true] {
        let fake = Fake { journal_fails_at: Some(3), ..Fake::long_turns(9000, 1000) };
        let store = setup(cx, fake);
        let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
        cx.run_until_parked();
        journal.read_with(cx, |j, _| assert!(j.older_error.is_some()));
        if filter {
            journal.update(cx, |j, cx| j.set_filter(JournalFilter { task_id: Some(SIDE.into()), kind: None }, cx));
        } else {
            set_state(cx, &store, MAIN, TaskState::Running);
        }
        cx.run_until_parked();
        journal.read_with(cx, |j, _| {
            assert!(j.older_error.is_none());
            assert_eq!(j.events.as_ref().unwrap().len(), if filter { 0 } else { 2000 });
        });
    }
}

#[gpui_kit::test]
async fn journal_a06_deconnexion_et_reconnexion(cx: &mut TestAppContext) {
    let fake = Fake { journal_fails_at: Some(2), ..Fake::long_turns(1500, 1) };
    let store = setup(cx, fake);
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    journal.update(cx, |j, cx| j.load_older(cx).detach());
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert!(j.older_error.is_some()));
    set_state(cx, &store, MAIN, TaskState::Running);
    store.update(cx, AgentsStore::disconnect);
    cx.run_until_parked();
    store.read_with(cx, |s, _| assert!(!s.connected));
    journal.read_with(cx, |j, _| assert!(j.events.is_none() && j.older_error.is_none() && !j.reading() && !j.more));
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(mock::MockHarness::new(mock::MockOptions::instant())))));
    store.update(cx, AgentsStore::connect).await;
    cx.run_until_parked();
    store.read_with(cx, |s, _| assert!(s.connected && s.epoch > 0));
    journal.read_with(cx, |j, _| {
        assert!(j.events.as_ref().unwrap().is_empty());
        assert!(!j.reading() && !j.shows_older() && j.older_error.is_none() && j.error.is_none());
    });
}

fn fact(seq: i64, turn: Option<i64>, kind: &str) -> JournalEvent {
    JournalEvent { seq, task_id: MAIN.into(), ts_ms: seq, turn, kind: kind.into(), payload: Default::default() }
}

fn message(task: &str, seq: i64, turn: i64) -> Update {
    let entry = Entry {
        v: 1, seq, ts_ms: seq, turn: Some(turn), role: Role::User, message: None,
        content: vec![Block::text("Suite")], origin: None,
    };
    Update::Entries { task_id: task.into(), seq, entries: vec![entry] }
}

#[gpui_kit::test]
fn journal_a06_ouvert_pendant_le_demarrage(cx: &mut TestAppContext) {
    let events = vec![fact(3, None, "engine.codex.program"), fact(2, None, "agents.loaded"), fact(1, None, "task.created")];
    let fake = Fake { events, ..Fake::new() };
    let (recent, calls) = (fake.recent.clone(), fake.journal_calls.clone());
    let store = setup(cx, fake);
    set_state(cx, &store, MAIN, TaskState::Starting);
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert_eq!(j.events.as_ref().unwrap().len(), 3));
    recent.lock().unwrap().push(fact(7, Some(1), "turn.started"));
    set_state(cx, &store, MAIN, TaskState::Running);
    assert_eq!(calls.load(Ordering::SeqCst), 3, "Running seul demande la première page");
    store.update(cx, |s, cx| s.on_update(message(MAIN, 7, 1), cx));
    cx.run_until_parked();
    set_state(cx, &store, MAIN, TaskState::Running);
    cx.run_until_parked();
    journal.read_with(cx, |j, _| {
        assert_eq!(j.events.as_ref().unwrap()[0].seq, 7);
        assert!(!j.turn_changed(MAIN));
    });
    assert_eq!(calls.load(Ordering::SeqCst), 4, "ouverture et passage en cours, sondes comprises");
}

/// Le store reçoit la projection du début après la réponse à la lecture de Running.
#[gpui_kit::test]
fn journal_a06_depart_en_file(cx: &mut TestAppContext) {
    let mut fake = Fake::long_turns(2300, 2300);
    fake.events.insert(0, fact(2305, Some(2), "turn.started"));
    let (recent, calls) = (fake.recent.clone(), fake.journal_calls.clone());
    let store = setup(cx, fake);
    set_state(cx, &store, MAIN, TaskState::Running);
    let filter = JournalFilter { task_id: Some(MAIN.into()), kind: None };
    let journal = cx.new(|cx| JournalPages::with_fill(filter, Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    journal.update(cx, |j, cx| j.load_older(cx).detach());
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert_eq!(j.events.as_ref().unwrap().len(), 2301));
    recent.lock().unwrap().push(fact(2311, Some(2), "turn.finished"));
    set_state(cx, &store, MAIN, TaskState::Idle);
    set_state(cx, &store, MAIN, TaskState::Running);
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert_eq!(j.events.as_ref().unwrap()[0].seq, 2311));
    let before = calls.load(Ordering::SeqCst);
    recent.lock().unwrap().insert(0, fact(2314, Some(3), "turn.started"));
    set_state(cx, &store, SIDE, TaskState::Running);
    store.update(cx, |s, cx| s.on_update(message(SIDE, 2313, 3), cx));
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), before, "autre session");
    store.update(cx, |s, cx| s.on_update(message(MAIN, 2314, 3), cx));
    cx.run_until_parked();
    journal.read_with(cx, |j, _| {
        let events = j.events.as_ref().unwrap();
        assert_eq!((events[0].seq, events.last().unwrap().seq, events.len()), (2314, 0, 2303));
        assert!(!j.turn_changed(MAIN) && !j.more);
    });
    store.update(cx, |s, cx| s.on_update(message(MAIN, 2314, 3), cx));
    store.update(cx, |s, cx| s.on_update(message(MAIN, 2318, 3), cx));
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), before + 4, "une seule relecture de quatre pages");
}

#[gpui_kit::test]
fn journal_a06_debut_absent(cx: &mut TestAppContext) {
    let fake = Fake { events: vec![fact(7, Some(1), "turn.started")], ..Fake::new() };
    let recent = fake.recent.clone();
    let store = setup(cx, fake);
    set_state(cx, &store, MAIN, TaskState::Running);
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    set_state(cx, &store, MAIN, TaskState::Idle);
    cx.run_until_parked();
    set_state(cx, &store, MAIN, TaskState::Starting);
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert!(j.turn_changed(MAIN), "le tour précédent ne reprend pas"));
    recent.lock().unwrap().push(fact(12, Some(2), "checkpoint.before_turn"));
    set_state(cx, &store, MAIN, TaskState::Running);
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert!(j.turn_changed(MAIN), "aucun début lu pour le tour 2"));
}

/// Un départ dans le fil sans changement de statut, et le journal rendu encore en retard.
#[gpui_kit::test]
fn journal_a06_fil_en_avance(cx: &mut TestAppContext) {
    let fake = Fake { events: vec![fact(7, Some(1), "turn.started")], ..Fake::new() };
    let (recent, calls) = (fake.recent.clone(), fake.journal_calls.clone());
    let store = setup(cx, fake);
    set_state(cx, &store, MAIN, TaskState::Running);
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    store.update(cx, |s, cx| s.on_update(message(MAIN, 14, 2), cx));
    cx.run_until_parked();
    store.update(cx, |s, cx| s.on_update(message(MAIN, 15, 2), cx));
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 4, "un seul appoint, sondes comprises");
    journal.read_with(cx, |j, _| assert!(j.turn_changed(MAIN), "le tour 1 reste neutre"));
    recent.lock().unwrap().push(fact(14, Some(2), "turn.started"));
    journal.update(cx, |j, cx| j.reload(cx).detach());
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert!(!j.turn_changed(MAIN)));
}

/// La fin du 2 relit déjà le début suivant. Bash peut reprendre le même numéro sans écrire de fin.
#[gpui_kit::test]
fn journal_a07_debut_lu_avant_running(cx: &mut TestAppContext) {
    for bash in [false, true] {
        let side = JournalEvent { task_id: SIDE.into(), ..fact(30, Some(1), "turn.started") };
        let fake = Fake { events: vec![side, fact(7, Some(2), "turn.started")], ..Fake::new() };
        let (recent, calls) = (fake.recent.clone(), fake.journal_calls.clone());
        let store = setup(cx, fake);
        store.update(cx, |s, _| s.bash = bash);
        set_state(cx, &store, MAIN, TaskState::Running);
        set_state(cx, &store, SIDE, TaskState::Running);
        let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
        cx.run_until_parked();
        let next = if bash { 2 } else { 3 };
        // La session voisine est plus récente que le tour sortant.
        recent.lock().unwrap().push(fact(34, Some(next), "turn.started"));
        if !bash {
            recent.lock().unwrap().push(fact(32, Some(2), "turn.finished"));
        }
        set_state(cx, &store, MAIN, TaskState::Idle);
        cx.run_until_parked();
        journal.read_with(cx, |j, _| assert_eq!(j.events.as_ref().unwrap()[0].seq, 34));
        set_state(cx, &store, MAIN, TaskState::Running);
        cx.run_until_parked();
        for manual in [false, true] {
            if manual {
                journal.update(cx, |j, cx| j.reload(cx).detach());
                cx.run_until_parked();
            }
            journal.read_with(cx, |j, _| {
                assert!(!j.turn_changed(MAIN), "le nouveau début est lu (Bash : {bash}, manuelle : {manual})");
                assert!(!j.turn_changed(SIDE));
                let grouping = Grouping { headers: false, complete: !j.more, day_of: &|_| None, working: &|task| !j.turn_changed(task) };
                let items = journal_items(j.events.as_ref().unwrap(), JournalView::Turns, &grouping);
                let states: Vec<_> = items.iter().filter_map(|item| match item {
                    JournalItem::Turn(t) if t.task_id == MAIN => Some(t.state),
                    _ => None,
                }).collect();
                assert_eq!(states, [TurnState::Running, if bash { TurnState::NoEnd } else { TurnState::Finished }]);
            });
        }
        assert_eq!(calls.load(Ordering::SeqCst), 8, "quatre lectures avec leur sonde");
    }
}

#[gpui_kit::test]
fn journal_a07_running_avant_reponse_sans_fin(cx: &mut TestAppContext) {
    let fake = Fake { events: vec![fact(7, Some(2), "turn.started")], ..Fake::new() };
    let (recent, calls) = (fake.recent.clone(), fake.journal_calls.clone());
    let store = setup(cx, fake);
    store.update(cx, |s, _| s.bash = true);
    set_state(cx, &store, MAIN, TaskState::Running);
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert!(!j.turn_changed(MAIN)));
    set_state(cx, &store, MAIN, TaskState::Idle);
    set_state(cx, &store, MAIN, TaskState::Running);
    assert_eq!(calls.load(Ordering::SeqCst), 3, "la réponse de fin est encore en vol");
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert!(j.turn_changed(MAIN), "le tour 2 sans fin reste neutre"));
    journal.update(cx, |j, cx| j.reload(cx).detach());
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert!(j.turn_changed(MAIN), "recharger ne ressuscite pas le tour 2"));
    recent.lock().unwrap().push(fact(12, Some(2), "turn.started"));
    journal.update(cx, |j, cx| j.reload(cx).detach());
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert!(!j.turn_changed(MAIN), "nouvelle occurrence du 2"));
    assert_eq!(calls.load(Ordering::SeqCst), 10);
}

/// Le début du 2 est déjà reçu au repos, mais la sonde en retarde la publication.
#[gpui_kit::test]
fn journal_a08_repos_entre_page_et_sonde(cx: &mut TestAppContext) {
    for (bash, next) in [(false, false), (true, false), (false, true), (true, true)] {
        let (probe, wait_probe) = futures::channel::oneshot::channel();
        let (end, wait_end) = futures::channel::oneshot::channel();
        let fake = Fake {
            events: vec![fact(7, Some(1), "turn.started")],
            held: std::sync::Mutex::new([(4, wait_probe), (5, wait_end)].into()),
            ..Fake::new()
        };
        let (recent, calls) = (fake.recent.clone(), fake.journal_calls.clone());
        let store = setup(cx, fake);
        store.update(cx, |s, _| s.bash = bash);
        let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
        cx.run_until_parked();
        recent.lock().unwrap().push(fact(12, Some(2), "turn.started"));
        if next {
            // Une borne globale (30) masquerait le prochain début de MAIN (14).
            recent.lock().unwrap().insert(0, JournalEvent { task_id: SIDE.into(), ..fact(30, Some(1), "turn.started") });
        }
        set_state(cx, &store, MAIN, TaskState::Running);
        cx.run_until_parked();
        assert_eq!(calls.load(Ordering::SeqCst), 4, "sonde en attente");
        journal.read_with(cx, |j, _| assert!(j.loading && j.events.as_ref().unwrap()[0].seq == 7));
        set_state(cx, &store, MAIN, TaskState::Idle);
        let turn = if next && !bash { 3 } else { 2 };
        if next {
            recent.lock().unwrap().insert(1, fact(14, Some(turn), "turn.started"));
        }
        probe.send(()).unwrap();
        cx.run_until_parked();
        assert_eq!(calls.load(Ordering::SeqCst), 5, "réponse de fin en attente");
        journal.read_with(cx, |j, _| assert_eq!(j.events.as_ref().unwrap().iter().find(|e| e.task_id == MAIN).unwrap().seq, 12));
        set_state(cx, &store, MAIN, TaskState::Running);
        recent.lock().unwrap().insert(usize::from(next), fact(15, Some(turn), "engine.message"));
        end.send(()).unwrap();
        cx.run_until_parked();
        assert_eq!(calls.load(Ordering::SeqCst), 8, "quatre lectures avec leurs sondes");
        journal.read_with(cx, |j, _| {
            assert!(!j.reading() && j.error.is_none());
            let events = j.events.as_ref().unwrap();
            assert_eq!(events.iter().find(|e| e.task_id == MAIN).unwrap().seq, 15, "suite lue sans fin");
            let grouping = Grouping { headers: false, complete: !j.more, day_of: &|_| None, working: &|task| !j.turn_changed(task) };
            let items = journal_items(events, JournalView::Turns, &grouping);
            let states: Vec<_> = items.iter().filter_map(|item| match item {
                JournalItem::Turn(t) if t.task_id == MAIN => Some(t.state),
                _ => None,
            }).collect();
            if next {
                assert_eq!(states, [TurnState::Running, TurnState::NoEnd, TurnState::NoEnd], "Bash {bash}");
            } else {
                assert_eq!(states, [TurnState::NoEnd, TurnState::NoEnd], "Bash {bash}");
            }
        });
    }
}

/// Cinq pages avant de retrouver la coupure. Sous Bash le second événement du même seq
/// franchit déjà le curseur, même si le numéro n'a pas diminué.
#[gpui_kit::test]
fn journal_a07_plus_ancien_sans_recouvrement(cx: &mut TestAppContext) {
    for bash in [false, true] {
        let mut fake = Fake { journal_fails_at: Some(2), ..Fake::long_turns(1500, 1) };
        if bash {
            fake.events.insert(500, fact(1000, None, "task.model_selected"));
        }
        let (recent, calls) = (fake.recent.clone(), fake.journal_calls.clone());
        let store = setup(cx, fake);
        store.update(cx, |s, _| s.bash = bash);
        let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
        cx.run_until_parked();
        journal.update(cx, |j, cx| j.load_older(cx).detach());
        cx.run_until_parked();
        journal.read_with(cx, |j, _| {
            assert_eq!(j.events.as_ref().unwrap().last().unwrap().seq, 1000);
            assert_eq!(j.older_error.as_deref(), Some("connexion coupée"));
        });
        let end = if bash { 3999 } else { 4000 };
        recent.lock().unwrap().extend((1500..end).rev().map(|seq| fact(seq, Some(seq + 1), "turn.started")));
        set_state(cx, &store, MAIN, TaskState::Running);
        cx.run_until_parked();
        for page in 1..=6 {
            journal.read_with(cx, |j, _| {
                let events = j.events.as_ref().unwrap();
                assert_eq!(events.len(), page * 500);
                let recovered = bash && page == 6;
                assert_eq!(j.older_error.as_deref(), (!recovered).then_some("connexion coupée"), "page {page}, Bash : {bash}");
                assert!(j.shows_older() && !j.reading());
            });
            journal.update(cx, |j, cx| {
                j.load_older(cx).detach();
                assert_eq!(j.older_error.is_some(), !(bash && page == 6), "attendre la réponse");
            });
            cx.run_until_parked();
        }
        journal.read_with(cx, |j, _| {
            let events = j.events.as_ref().unwrap();
            assert_eq!(events.last().unwrap().seq, 500);
            assert_eq!(events.iter().filter(|e| e.seq == 1000).count(), if bash { 2 } else { 1 });
            assert!(j.more && j.older_error.is_none());
        });
        assert_eq!(calls.load(Ordering::SeqCst), 9);
    }
}

/// La relecture manuelle retrouve le curseur, puis la réponse vide prouve la fin.
#[gpui_kit::test]
fn journal_a07_fin_prouvee_apres_echec(cx: &mut TestAppContext) {
    let fake = Fake { journal_fails_at: Some(2), ..Fake::long_turns(500, 1) };
    let calls = fake.journal_calls.clone();
    setup(cx, fake);
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    journal.update(cx, |j, cx| j.load_older(cx).detach());
    cx.run_until_parked();
    journal.update(cx, |j, cx| {
        j.reload(cx).detach();
        assert_eq!(j.older_error.as_deref(), Some("connexion coupée"));
    });
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert!(j.shows_older() && j.older_error.is_some()));
    journal.update(cx, |j, cx| j.load_older(cx).detach());
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert!(!j.shows_older() && j.older_error.is_none() && !j.more));
    assert_eq!(calls.load(Ordering::SeqCst), 4);
}

#[gpui_kit::test]
fn journal_a07_echec_tardif_apres_filtre(cx: &mut TestAppContext) {
    let fake = Fake { journal_fails_at: Some(2), ..Fake::long_turns(1500, 1) };
    let calls = fake.journal_calls.clone();
    setup(cx, fake);
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    journal.update(cx, |j, cx| {
        j.load_older(cx).detach();
        assert!(j.older);
        j.set_filter(JournalFilter { task_id: Some(SIDE.into()), kind: None }, cx);
    });
    cx.run_until_parked();
    journal.read_with(cx, |j, _| {
        assert!(j.events.as_ref().unwrap().is_empty() && j.older_error.is_none() && !j.reading());
    });
    journal.update(cx, |j, cx| j.set_filter(JournalFilter::default(), cx));
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert!(j.older_error.is_none() && j.more && j.events.as_ref().unwrap().len() == 500));
    assert_eq!(calls.load(Ordering::SeqCst), 4);
}

/// Revue RJRN-R03 · d'anciens tours sont consultés (« Plus ancien ») quand un tour commence : la
/// relecture d'elle-même les garde, sans trou ni doublon ; « Recharger » repart de la fin.
#[gpui_kit::test]
fn journal_relecture_d_elle_meme_garde_les_anciens(cx: &mut TestAppContext) {
    let store = setup(cx, Fake::long_turns(9000, 1000));
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    let page = journal.read_with(cx, |j, _| j.events.as_ref().unwrap().len());
    journal.update(cx, |j, cx| j.load_older(cx).detach());
    cx.run_until_parked();
    let oldest = journal.read_with(cx, |j, _| j.events.as_ref().unwrap().last().unwrap().seq);
    set_state(cx, &store, MAIN, TaskState::Running);
    cx.run_until_parked();
    journal.read_with(cx, |j, _| {
        let events = j.events.as_ref().unwrap();
        assert_eq!((events.len(), events.last().unwrap().seq), (2 * page, oldest), "les anciens tours restent");
        assert!(events.windows(2).all(|w| w[0].seq == w[1].seq + 1), "ni trou ni doublon");
        assert!(j.more && !j.reading() && !j.turn_changed(MAIN));
    });
    journal.update(cx, |j, cx| j.reload(cx).detach());
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert_eq!(j.events.as_ref().unwrap().len(), page));
}

/// Revue RJRN-R04 · tout le journal est lu ; un tour commence, et la relecture prouve la fin elle
/// aussi : « Plus ancien » ne revient pas.
#[gpui_kit::test]
fn journal_relecture_d_elle_meme_garde_la_fin_prouvee(cx: &mut TestAppContext) {
    let store = setup(cx, Fake::new());
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    // L'ancienne lecture croyait qu'il en restait ; la relecture va jusqu'au bout.
    journal.update(cx, |j, _| j.more = true);
    set_state(cx, &store, MAIN, TaskState::Running);
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert!(!j.more && j.events.as_ref().unwrap().len() == 250));
}

/// Deux lectures qui ne se rejoignent pas : la nouvelle reste seule, sans trou caché.
#[test]
fn anciens_gardes_seulement_s_ils_se_suivent() {
    let events = |from: i64, to: i64| Fake::long_turns(to, 10).events.into_iter().filter(|e| e.seq >= from).collect::<Vec<_>>();
    let seqs = |list: &[JournalEvent]| list.iter().map(|e| e.seq).collect::<Vec<_>>();
    let mut fresh = events(20, 30);
    assert!(keep_older(&mut fresh, &events(5, 25)));
    assert_eq!(seqs(&fresh), (5..30).rev().collect::<Vec<_>>());
    // Bash recalcule la charge de l'événement à la frontière : il n'est pas doublé pour autant.
    let (mut fresh, mut shown) = (events(20, 30), events(5, 25));
    shown.iter_mut().find(|e| e.seq == 20).unwrap().payload.insert("mode".into(), serde_json::json!("plan"));
    assert!(keep_older(&mut fresh, &shown));
    assert_eq!(seqs(&fresh), (5..30).rev().collect::<Vec<_>>());
    let mut fresh = events(20, 30);
    assert!(!keep_older(&mut fresh, &events(0, 15)) && fresh.len() == 10);
}

/// JRN-A03 · point 1 · une relecture au changement de tour en échec : l'échec est dit, le
/// tour lu reste neutre, et rien n'est relancé avant un autre changement de tour.
#[gpui_kit::test]
fn journal_changement_de_tour_en_echec(cx: &mut TestAppContext) {
    let fake = Fake { journal_fails_at: Some(3), ..Fake::new() };
    let (recent, calls) = (fake.recent.clone(), fake.journal_calls.clone());
    let store = setup(cx, fake);
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    set_state(cx, &store, MAIN, TaskState::Running);
    cx.run_until_parked();
    journal.read_with(cx, |j, _| {
        assert_eq!(j.error.as_deref(), Some("connexion coupée"));
        assert!(j.turn_changed(MAIN) && j.events.as_ref().unwrap().len() == 250, "les lignes restent, l'état du tour lu est neutre");
    });
    store.update(cx, |s, cx| s.changed(cx));
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 3, "pas de relance aveugle");
    // La fin relance la lecture. Le tour suivant commence avant sa réponse.
    set_state(cx, &store, MAIN, TaskState::Idle);
    assert_eq!(calls.load(Ordering::SeqCst), 4, "relecture à la fin du tour");
    recent.lock().unwrap().push(fact(260, Some(2), "turn.started"));
    set_state(cx, &store, MAIN, TaskState::Running);
    assert_eq!(calls.load(Ordering::SeqCst), 4, "le démarrage attend la lecture de fin");
    journal.read_with(cx, |j, _| assert!(j.turn_changed(MAIN)));
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 7, "fin puis démarrage, chacun avec sa sonde");
    journal.read_with(cx, |j, _| assert!(j.error.is_none() && !j.turn_changed(MAIN)));
}

/// JRN-A01/A02 · une page qui donne assez de lignes n'en lit pas d'autre (la sonde d'une page
/// courte exceptée) ; sans lecture d'appoint (Approbations), des pages de 100, une par lecture.
#[gpui_kit::test]
fn journal_sans_appoint_inutile(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let calls = fake.journal_calls.clone();
    setup(cx, fake);
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    journal.read_with(cx, |j, _| {
        assert_eq!(j.events.as_ref().unwrap().len(), 250);
        assert!(!j.more, "la page courte est sondée : la page vide prouve la fin");
    });
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let fake = Fake::long_turns(900, 50);
    let calls = fake.journal_calls.clone();
    setup(cx, fake);
    let plain = cx.new(|cx| JournalPages::new(JournalFilter::default(), cx));
    cx.run_until_parked();
    plain.read_with(cx, |j, _| assert_eq!((j.page(), j.events.as_ref().unwrap().len()), (JOURNAL_PAGE, 100)));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

/// JRN-A01 · une page d'appoint en échec : ce qui est lu reste, l'échec est dit sous
/// « Plus ancien », qui reprend où la lecture s'est arrêtée.
#[gpui_kit::test]
fn journal_appoint_en_echec_puis_reprise(cx: &mut TestAppContext) {
    let fake = Fake { journal_fails_at: Some(3), ..Fake::long_turns(9000, 1000) };
    setup(cx, fake);
    let journal = cx.new(|cx| JournalPages::with_fill(JournalFilter::default(), Some(JOURNAL_FILL), cx));
    cx.run_until_parked();
    journal.read_with(cx, |j, _| {
        assert_eq!(j.events.as_ref().unwrap().len(), 1000);
        assert_eq!(j.older_error.as_deref(), Some("connexion coupée"));
        assert!(j.error.is_none() && !j.loading && j.shows_older());
    });
    journal.update(cx, |j, cx| j.load_older(cx).detach());
    cx.run_until_parked();
    journal.read_with(cx, |j, _| {
        let events = j.events.as_ref().unwrap();
        assert_eq!(events.len(), 3000);
        assert!(events.windows(2).all(|w| w[0].seq == w[1].seq + 1), "repris sans trou");
        assert!(j.older_error.is_none());
    });
}

/// Un harness sans `harness_journal` : « Non disponible avec cette version du harness » ; une
/// déconnexion oublie la page, la reconnexion la relit.
#[gpui_kit::test]
fn journal_absent_et_reconnexion(cx: &mut TestAppContext) {
    let store = setup(cx, Fake { journal_missing: true, ..Fake::new() });
    let journal = cx.new(|cx| JournalPages::new(JournalFilter::kind("permission.decided"), cx));
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert!(j.missing && j.events.is_none() && j.error.is_none()));
    store.update(cx, |s, cx| {
        s.connected = false;
        s.changed(cx);
    });
    cx.run_until_parked();
    journal.read_with(cx, |j, _| assert!(j.events.is_none()));
}

/// UsagePage : « sans harness_activity, dit tel quel » ; les historiques locaux ne sont lus que
/// sur demande, puis oubliés quand l'accord est retiré.
#[gpui_kit::test]
fn activite_du_journal_et_historiques_locaux(cx: &mut TestAppContext) {
    let fake = Fake { activity_missing: true, ..Fake::new() };
    let calls = fake.local_calls.clone();
    setup(cx, fake);
    let activity = cx.update(UsageActivityStore::global);
    activity.update(cx, |a, cx| a.load_journal(false, cx).detach());
    cx.run_until_parked();
    activity.read_with(cx, |a, _| assert!(a.journal.unsupported && a.journal.read.data.is_none()));
    // Non relu sans `force`.
    activity.update(cx, |a, cx| a.load_journal(false, cx).detach());
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    activity.update(cx, |a, cx| a.load_local(false, cx).detach());
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    activity.read_with(cx, |a, _| {
        assert_eq!(a.local.read.data.as_ref().map(|d| d.len()), Some(1));
        assert_eq!(a.local.warnings, ["Claude Code : illisible"]);
    });
    // Une lecture fraîche suffit.
    activity.update(cx, |a, cx| a.load_local(false, cx).detach());
    cx.run_until_parked();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    activity.update(cx, |a, cx| a.drop_local(cx));
    activity.read_with(cx, |a, _| assert!(a.local.read.data.is_none() && a.local.warnings.is_empty()));
}

/// Le journal de l'activité lu quand le harness a `harness_activity`.
#[gpui_kit::test]
fn activite_du_journal_lue(cx: &mut TestAppContext) {
    setup(cx, Fake::new());
    let activity = cx.update(UsageActivityStore::global);
    activity.update(cx, |a, cx| a.load_journal(false, cx).detach());
    cx.run_until_parked();
    activity.read_with(cx, |a, _| {
        assert!(!a.journal.unsupported && !a.journal.read.loading);
        assert_eq!(a.journal.read.data.as_ref().map(|d| d[0].provider.as_str()), Some("claude"));
    });
}

/// ApprovalsPage / activité : ouvrir la tâche d'un chat latéral ouvre sa mère sur l'onglet
/// « Chat latéral », le panneau de contexte ouvert ; une tâche inconnue ne fait rien.
#[gpui_kit::test]
fn ouvrir_un_chat_lateral(cx: &mut TestAppContext) {
    let store = setup(cx, Fake::new());
    store.update(cx, |s, cx| {
        s.view = View::Settings;
        s.context_open = false;
        s.changed(cx);
    });
    cx.update(|cx| {
        let info = task_info(AgentsStore::global(cx).read(cx), SIDE);
        assert_eq!((info.session.as_str(), info.side, info.known, info.title.as_str()), (MAIN, true, true, "Filtre des sessions"));
        open_task("desk-1795949999999-zzzzzz", cx);
    });
    store.read_with(cx, |s, _| assert_eq!(s.view, View::Settings));
    cx.update(|cx| open_task(SIDE, cx));
    store.read_with(cx, |s, _| {
        assert_eq!(s.view, View::Sessions);
        assert_eq!(s.panes, [MAIN]);
        assert!(s.context_open);
    });
    let tabs = cx.update(ReviewTabs::global);
    tabs.read_with(cx, |t, _| assert_eq!(*active_tab(&t.tabs(MAIN)), ReviewTab::Side));
}

// ---------- US37 · connecteurs MCP par session (T185) ----------

mod mcp_presence {
    use std::collections::HashSet;
    use std::sync::Mutex;

    use futures::channel::oneshot;

    use super::*;
    use crate::harness::mock::{MockHarness, MockOptions};
    use crate::settings::mcp::catalog::{CATALOG, CatalogContext, Verdict, catalog_rows};
    use crate::settings::mcp::fixture::{PresenceFixture, five_states, server};
    use crate::settings::mcp::presence::{CONNECT, DISCONNECT, McpPresence, McpTaskCapabilities, STATUSES, StaleReason, ToolsKnowledge};
    use crate::settings::mcp::{McpForm, build_mcp_config};
    use crate::store::HarnessLink;

    /// Deux sessions ouvertes sur deux projets distincts, même catalogue et même fichier.
    const A: &str = "desk-1795940000000-aaaaaa";
    const B: &str = "desk-1795941000000-bbbbbb";
    const WRITES: [&str; 3] = ["harness_mcp_add", "harness_mcp_remove", "harness_mcp_enable"];

    struct Host {
        store: Entity<AgentsStore>,
        mock: MockHarness,
        fixture: PresenceFixture,
        presence: Entity<McpPresence>,
    }

    fn task(id: &str, repo: &str) -> TaskView {
        TaskView { repo: repo.into(), account: Some("compte-1".into()), ..view(id) }
    }

    /// Le harness simulé avec le double des opérations par tâche : A a les cinq états, B un seul
    /// serveur `docs` en attente. Le store est connecté et son inventaire relu sur le simulateur.
    fn host(cx: &mut TestAppContext) -> Host {
        // Le simulateur et ses déclarations de démonstration (`fetch`, `github`, `docs`), avec un
        // inventaire de méthodes auquel le double ajoute les siennes.
        let mock = MockHarness::new(MockOptions { plan_decision: true, fixtures: true, ..MockOptions::instant() });
        let fixture = PresenceFixture::install(&mock, &[(A, five_states()), (B, vec![server("docs", McpStatus::Pending)])]);
        let methods: Vec<String> = serde_json::from_value(MockHarness::block_on(mock.call("harness_methods", Value::Null)).unwrap()).unwrap();
        let (store, presence) = cx.update(|cx| {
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
            let presence = McpPresence::global(cx);
            presence.update(cx, |p, _| p.set_clock(|| 1_000));
            (store, presence)
        });
        mock.clear_calls();
        Host { store, mock, fixture, presence }
    }

    fn kinds(h: &Host, cx: &mut TestAppContext, task: &str) -> Vec<(String, McpStatusKind)> {
        h.presence.read_with(cx, |p, _| {
            p.slot(task).and_then(|s| s.read.as_ref()).map(|r| r.servers.iter().map(|s| (s.id.clone(), s.status.kind())).collect()).unwrap_or_default()
        })
    }

    fn load(h: &Host, cx: &mut TestAppContext, task: &str) {
        h.presence.update(cx, |p, cx| p.load(task, cx).detach());
        cx.run_until_parked();
    }

    fn act(h: &Host, cx: &mut TestAppContext, connect: bool, task: &str, id: &str) {
        h.presence.update(cx, |p, cx| if connect { p.connect(task, id, cx) } else { p.disconnect(task, id, cx) }.detach());
    }

    fn settings_now(h: &Host, cx: &mut TestAppContext) -> Option<McpSettings> {
        h.store.update(cx, |s, cx| s.load_mcp(true, cx).detach());
        cx.run_until_parked();
        h.store.read_with(cx, |s, _| s.mcp.settings.clone())
    }

    fn no_writes(h: &Host) {
        for m in WRITES {
            assert!(h.mock.calls_to(m).is_empty(), "{m} appelé : {:?}", h.mock.calls_to(m));
        }
    }

    /// AC-37.1 et SC-037 : les cinq états d'une session restent distincts ; connecter `docs` dans
    /// A ne change que A, ni B, ni le fichier ; les outils restent inconnus faute de découverte.
    #[gpui_kit::test]
    fn cinq_etats_et_activation_locale_a_une_seule_session(cx: &mut TestAppContext) {
        let h = host(cx);
        let before = settings_now(&h, cx).expect("serveurs relus");
        load(&h, cx, A);
        load(&h, cx, B);
        let a = kinds(&h, cx, A);
        assert_eq!(a.iter().map(|(_, k)| *k).collect::<std::collections::BTreeSet<_>>().len(), 5, "{a:?}");
        assert!(!a.iter().any(|(_, k)| *k == McpStatusKind::Unknown));
        assert_eq!(kinds(&h, cx, B), [("docs".to_string(), McpStatusKind::Pending)]);

        act(&h, cx, true, A, "docs");
        cx.run_until_parked();
        assert_eq!(h.mock.calls_to(CONNECT), [json!({"taskId": A, "name": "docs"})]);
        assert!(kinds(&h, cx, A).contains(&("docs".to_string(), McpStatusKind::Connected)));
        // B : ni sa lecture, ni l'hôte, ni une relecture ne changent.
        assert_eq!(kinds(&h, cx, B), [("docs".to_string(), McpStatusKind::Pending)]);
        assert_eq!(h.fixture.statuses(B), [server("docs", McpStatus::Pending)]);
        load(&h, cx, B);
        assert_eq!(kinds(&h, cx, B), [("docs".to_string(), McpStatusKind::Pending)]);
        // Le réglage global et les projets ne sont pas réécrits.
        no_writes(&h);
        assert_eq!(settings_now(&h, cx), Some(before));
        h.presence.read_with(cx, |p, _| {
            assert_eq!(p.tools(A, "docs"), ToolsKnowledge::Unknown);
            let read = p.slot(A).and_then(|s| s.read.as_ref()).unwrap();
            assert_eq!((read.project.as_str(), read.observed_at_ms, read.current()), ("/projets/a", 1_000, true));
        });
        // Aucune sonde ni outil demandé de lui-même.
        assert!(h.mock.calls_to("harness_mcp_probe").is_empty());
    }

    /// T185 et AC-37.2 : le catalogue relu contre les serveurs de l'hôte, sans doublon ni
    /// écriture. Le simulateur déclare déjà `fetch` (même définition) et un `github` stdio (autre
    /// définition) : l'un « déjà présent », l'autre en conflit, aucun n'est reproposé ; un ajout
    /// manuel homonyme reste refusé par l'hôte sans rien écraser.
    #[gpui_kit::test]
    fn catalogue_deduplique_contre_les_serveurs_relus(cx: &mut TestAppContext) {
        let h = host(cx);
        let settings = settings_now(&h, cx).expect("serveurs relus");
        h.mock.clear_calls();
        let can_add = h.store.read_with(cx, |s, _| s.harness_offers("harness_mcp_add"));
        assert!(can_add);
        let rows = catalog_rows(CatalogContext { settings: Some(&settings), can_add });
        let ids: HashSet<&str> = rows.iter().map(|r| r.entry.id).collect();
        assert_eq!(ids.len(), rows.len());
        assert_eq!(rows.len(), CATALOG.len());
        let of = |id: &str| rows.iter().find(|r| r.entry.id == id).unwrap().verdict.clone();
        assert!(matches!(of("fetch"), Verdict::AlreadyPresent { .. }), "{:?}", of("fetch"));
        assert!(matches!(of("github"), Verdict::Conflict { .. }), "{:?}", of("github"));
        assert!(of("github").text().contains("kept as is"));
        assert_eq!(of("filesystem"), Verdict::Ready);
        assert_eq!(rows.iter().filter(|r| r.verdict.allows_draft()).count(), 1);
        // Relire le catalogue n'écrit rien et ne joint aucun serveur.
        assert!(h.mock.calls().is_empty(), "{:?}", h.mock.calls());
        // L'ajout manuel est conservé ; homonyme, il est refusé et rien n'est écrasé.
        let form = McpForm { name: "github".into(), transport: crate::settings::mcp::McpTransport::Http, url: "https://api.githubcopilot.com/mcp/".into(), ..Default::default() };
        h.store.update(cx, |s, cx| s.add_mcp_server("github", build_mcp_config(&form), cx).detach());
        cx.run_until_parked();
        assert_eq!(h.mock.calls_to("harness_mcp_add").len(), 1);
        let refusal = h.store.read_with(cx, |s, _| s.mcp.action_error.clone()).unwrap_or_default();
        assert!(refusal.contains("github"), "{refusal}");
        assert_eq!(settings_now(&h, cx), Some(settings));
    }

    /// Protocole absent : inventaire en attente, sans la méthode, lien non prêt, Bash, ou hôte
    /// qui répond « méthode inconnue ». Rien ne part, la page le dit.
    #[gpui_kit::test]
    fn protocole_indisponible(cx: &mut TestAppContext) {
        let h = host(cx);
        let unsupported = |h: &Host, cx: &mut TestAppContext| h.presence.read_with(cx, |p, _| p.slot(A).is_some_and(|s| s.unsupported && s.read.is_none()));
        let full = h.store.read_with(cx, |s, _| s.harness_methods.clone());
        type Case = Box<dyn Fn(&mut AgentsStore)>;
        let cases: [Case; 4] = [
            Box::new(|s| s.harness_methods = None),
            Box::new(|s| {
                if let Some(m) = s.harness_methods.as_mut() {
                    m.remove(STATUSES);
                }
            }),
            Box::new(|s| s.link = HarnessLink::Connecting { attempt: 1 }),
            Box::new(|s| s.bash = true),
        ];
        for change in cases {
            h.store.update(cx, |s, _| {
                s.harness_methods = full.clone();
                s.link = HarnessLink::Ready;
                s.bash = false;
                change(s);
            });
            assert!(h.store.read_with(cx, |s, _| McpTaskCapabilities::of(s).none()));
            load(&h, cx, A);
            assert!(unsupported(&h, cx));
            act(&h, cx, true, A, "docs");
            cx.run_until_parked();
        }
        assert!(h.mock.calls_to(STATUSES).is_empty() && h.mock.calls_to(CONNECT).is_empty());
        // Annoncée, mais l'hôte ne la connaît pas.
        h.store.update(cx, |s, _| {
            s.harness_methods = full.clone();
            s.link = HarnessLink::Ready;
            s.bash = false;
        });
        h.mock.set_override(STATUSES, Some(Arc::new(|_, _| Box::pin(async { Err("unknown method: harness_mcp_statuses".to_string()) }))));
        load(&h, cx, A);
        assert!(unsupported(&h, cx));
        assert!(h.presence.read_with(cx, |p, _| p.slot(A).unwrap().error.is_none()));
        // Lecture offerte, connexion non annoncée : refus sans appel.
        h.fixture_reinstall();
        h.store.update(cx, |s, _| {
            if let Some(m) = s.harness_methods.as_mut() {
                m.remove(CONNECT);
            }
        });
        load(&h, cx, A);
        act(&h, cx, true, A, "docs");
        cx.run_until_parked();
        assert!(h.mock.calls_to(CONNECT).is_empty());
        assert!(h.presence.read_with(cx, |p, _| p.slot(A).unwrap().action_error.as_deref().is_some_and(|e| e.contains("does not offer"))));
    }

    impl Host {
        /// Rétablit le double après un remplacement de test.
        fn fixture_reinstall(&self) {
            let _ = PresenceFixture::install(&self.mock, &[(A, five_states()), (B, vec![server("docs", McpStatus::Pending)])]);
        }
    }

    /// Serveur non découvert, aucune lecture, double clic : refus sans appel, un seul effet.
    #[gpui_kit::test]
    fn serveur_non_decouvert_et_sans_double_effet(cx: &mut TestAppContext) {
        let h = host(cx);
        act(&h, cx, true, A, "docs");
        cx.run_until_parked();
        assert!(h.mock.calls_to(CONNECT).is_empty());
        load(&h, cx, A);
        act(&h, cx, true, A, "fantome");
        cx.run_until_parked();
        assert!(h.mock.calls_to(CONNECT).is_empty());
        assert!(h.presence.read_with(cx, |p, _| p.slot(A).unwrap().action_error.as_deref().is_some_and(|e| e.contains("not reported"))));
        act(&h, cx, true, A, "docs");
        act(&h, cx, true, A, "docs");
        act(&h, cx, false, A, "docs");
        cx.run_until_parked();
        assert_eq!(h.mock.calls_to(CONNECT).len(), 1);
        assert!(h.mock.calls_to(DISCONNECT).is_empty());
        no_writes(&h);
    }

    /// AC-37.3 : le serveur cesse de répondre ; déconnecté dans A, puis le lien est coupé : la
    /// dernière observation reste datée et périmée ; au retour, l'état de A est relu, B et le
    /// fichier sont intacts.
    #[gpui_kit::test]
    fn coupure_datee_puis_reprise(cx: &mut TestAppContext) {
        let h = host(cx);
        let before = settings_now(&h, cx);
        load(&h, cx, A);
        load(&h, cx, B);
        act(&h, cx, true, A, "docs");
        cx.run_until_parked();
        h.fixture.set(A, "docs", McpStatus::Failed { error: "No answer since the test.".into() });
        load(&h, cx, A);
        assert!(kinds(&h, cx, A).contains(&("docs".to_string(), McpStatusKind::Failed)));
        act(&h, cx, false, A, "docs");
        cx.run_until_parked();
        assert_eq!(h.mock.calls_to(DISCONNECT), [json!({"taskId": A, "name": "docs"})]);
        assert!(kinds(&h, cx, A).contains(&("docs".to_string(), McpStatusKind::Disabled)));
        // Coupure : rien n'est effacé, la date reste celle de la dernière réponse.
        h.store.update(cx, |s, cx| {
            s.connected = false;
            s.link = HarnessLink::Lost { reason: "arrêt".into(), attempts: None };
            s.changed(cx);
        });
        cx.run_until_parked();
        h.presence.read_with(cx, |p, _| {
            let read = p.slot(A).and_then(|s| s.read.as_ref()).unwrap();
            assert_eq!((read.observed_at_ms, read.stale), (1_000, Some(StaleReason::HostLost)));
            assert!(read.server("docs").is_some());
        });
        // Une action sur une lecture périmée est refusée sans appel.
        h.mock.clear_calls();
        act(&h, cx, true, A, "docs");
        cx.run_until_parked();
        assert!(h.mock.calls_to(CONNECT).is_empty() && h.mock.calls_to(STATUSES).is_empty());
        // Retour : la session rouverte relit son état, daté de la nouvelle réponse.
        h.store.update(cx, |s, cx| {
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.changed(cx);
        });
        cx.run_until_parked();
        assert!(h.presence.read_with(cx, |p, _| p.slot(A).and_then(|s| s.read.as_ref()).unwrap().stale == Some(StaleReason::HostLost)));
        h.presence.update(cx, |p, _| p.set_clock(|| 2_000));
        load(&h, cx, A);
        h.presence.read_with(cx, |p, _| {
            let read = p.slot(A).and_then(|s| s.read.as_ref()).unwrap();
            assert_eq!((read.observed_at_ms, read.stale), (2_000, None));
        });
        assert!(kinds(&h, cx, A).contains(&("docs".to_string(), McpStatusKind::Disabled)));
        assert_eq!(h.fixture.statuses(B), [server("docs", McpStatus::Pending)]);
        assert_eq!(kinds(&h, cx, B), [("docs".to_string(), McpStatusKind::Pending)]);
        no_writes(&h);
        assert_eq!(settings_now(&h, cx), before);
    }

    type Pending = Arc<Mutex<Vec<oneshot::Sender<Result<Value, String>>>>>;

    /// `method` ne répond que quand le test le décide.
    fn held(mock: &MockHarness, method: &str) -> Pending {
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

    fn release(pending: &Pending, reply: Value) {
        for tx in pending.lock().unwrap().drain(..) {
            let _ = tx.send(Ok(reply.clone()));
        }
    }

    /// Réponses tardives : après un changement de compte, d'hôte, ou une demande plus récente,
    /// la réponse est écartée.
    #[gpui_kit::test]
    fn relecture_tardive_ecartee(cx: &mut TestAppContext) {
        let h = host(cx);
        let gate = held(&h.mock, STATUSES);
        let five = serde_json::to_value(five_states()).unwrap();
        // Changement de compte pendant la lecture.
        h.presence.update(cx, |p, cx| p.load(A, cx).detach());
        cx.run_until_parked();
        h.store.update(cx, |s, cx| {
            s.tasks.get_mut(A).unwrap().account = Some("compte-2".into());
            s.changed(cx);
        });
        release(&gate, five.clone());
        cx.run_until_parked();
        assert!(h.presence.read_with(cx, |p, _| p.slot(A).is_some_and(|s| s.read.is_none() && !s.loading)));
        // Une lecture acquise, puis un autre hôte répond pendant la relecture.
        h.presence.update(cx, |p, cx| p.load(A, cx).detach());
        cx.run_until_parked();
        release(&gate, five.clone());
        cx.run_until_parked();
        assert_eq!(kinds(&h, cx, A).len(), 5);
        h.presence.update(cx, |p, cx| p.load(A, cx).detach());
        cx.run_until_parked();
        cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant())))));
        h.store.update(cx, |s, cx| s.changed(cx));
        cx.run_until_parked();
        release(&gate, json!([]));
        cx.run_until_parked();
        h.presence.read_with(cx, |p, _| {
            let read = p.slot(A).and_then(|s| s.read.as_ref()).unwrap();
            assert_eq!((read.servers.len(), read.stale), (5, Some(StaleReason::HostChanged)));
        });
        // Une action sur l'ancien hôte est refusée, et dite.
        act(&h, cx, true, A, "docs");
        cx.run_until_parked();
        assert!(h.mock.calls_to(CONNECT).is_empty());
        let error = h.presence.read_with(cx, |p, _| p.slot(A).unwrap().action_error.clone()).unwrap_or_default();
        assert!(error.contains("No current state"), "{error}");
    }

    /// Deux demandes de suite : seule la plus récente compte, dans l'ordre d'arrivée inverse.
    #[gpui_kit::test]
    fn reponses_hors_ordre(cx: &mut TestAppContext) {
        let h = host(cx);
        let pending: Pending = Arc::default();
        let keep = pending.clone();
        h.mock.set_override(
            STATUSES,
            Some(Arc::new(move |_, _| {
                let (tx, rx) = oneshot::channel();
                keep.lock().unwrap().push(tx);
                Box::pin(async move { rx.await.unwrap_or_else(|_| Err("abandon".into())) })
            })),
        );
        h.presence.update(cx, |p, cx| p.load(A, cx).detach());
        h.presence.update(cx, |p, cx| p.load(A, cx).detach());
        cx.run_until_parked();
        let mut senders: Vec<_> = pending.lock().unwrap().drain(..).collect();
        assert_eq!(senders.len(), 2);
        let newest = senders.pop().unwrap();
        let oldest = senders.pop().unwrap();
        let _ = newest.send(Ok(serde_json::to_value(vec![server("docs", McpStatus::Connected)]).unwrap()));
        cx.run_until_parked();
        let _ = oldest.send(Ok(serde_json::to_value(five_states()).unwrap()));
        cx.run_until_parked();
        assert_eq!(kinds(&h, cx, A), [("docs".to_string(), McpStatusKind::Connected)]);
    }

    /// Effet incertain : un échec de connexion n'est jamais rejoué, l'état est relu une fois ; une
    /// coupure pendant l'action la laisse non confirmée, sans relance ni relecture.
    #[gpui_kit::test]
    fn action_incertaine_jamais_rejouee(cx: &mut TestAppContext) {
        let h = host(cx);
        load(&h, cx, A);
        h.mock.set_override(CONNECT, Some(Arc::new(|_, _| Box::pin(async { Err("connection reset by peer".to_string()) }))));
        h.mock.clear_calls();
        act(&h, cx, true, A, "docs");
        cx.run_until_parked();
        assert_eq!(h.mock.calls_to(CONNECT).len(), 1);
        assert_eq!(h.mock.calls_to(STATUSES).len(), 1);
        let error = h.presence.read_with(cx, |p, _| p.slot(A).unwrap().action_error.clone()).unwrap();
        assert!(error.contains("Not confirmed for docs") && error.contains("nothing is retried"), "{error}");
        // Coupure pendant l'action.
        let gate = held(&h.mock, CONNECT);
        h.mock.clear_calls();
        act(&h, cx, true, A, "docs");
        cx.run_until_parked();
        h.store.update(cx, |s, cx| {
            s.connected = false;
            s.changed(cx);
        });
        cx.run_until_parked();
        release(&gate, Value::Null);
        cx.run_until_parked();
        assert_eq!(h.mock.calls_to(CONNECT).len(), 1);
        assert!(h.mock.calls_to(STATUSES).is_empty());
        h.presence.read_with(cx, |p, _| {
            let slot = p.slot(A).unwrap();
            assert!(slot.action.is_none());
            assert!(slot.action_error.as_deref().is_some_and(|e| e.contains("harness disconnected")), "{:?}", slot.action_error);
        });
        no_writes(&h);
    }
}

// ---------- US38 · autorisation interactive et prompts MCP (T189) ----------

mod mcp_auth {
    use std::collections::HashSet;
    use std::sync::Mutex;

    use futures::channel::oneshot;
    use inser_core::i18n::{Language, with_language};

    use super::*;
    use crate::compose::drafts::{Draft, DraftsStore};
    use crate::compose::prompts::{PromptInserts, PromptRefusal};
    use crate::harness::mock::{MockHarness, MockOptions};
    use crate::settings::mcp::auth::{
        AttemptEnd, AttemptPhase, Invalidation, LOGIN, LOGIN_CANCEL, LOGIN_STATUS, LOGOUT, McpAuth, McpAuthCapabilities, PROMPT, PROMPTS, PreviewPhase, missing_text,
    };
    use crate::settings::mcp::auth_fixture::{AuthFixture, FIXTURE_ID, FIXTURE_NAME};
    use crate::settings::mcp::fixture::{PresenceFixture, server};
    use crate::settings::mcp::presence::{McpPresence, StaleReason};
    use crate::store::HarnessLink;

    const A: &str = "desk-1795940000000-aaaaaa";
    const B: &str = "desk-1795941000000-bbbbbb";
    const DRAFT: &str = "Mon brouillon déjà commencé";

    struct Host {
        store: Entity<AgentsStore>,
        mock: MockHarness,
        auth_fixture: AuthFixture,
        presence: Entity<McpPresence>,
        auth: Entity<McpAuth>,
        drafts: Entity<DraftsStore>,
    }

    fn task(id: &str, repo: &str) -> TaskView {
        TaskView { repo: repo.into(), account: Some("compte-1".into()), ..view(id) }
    }

    /// A et B ouvertes ; le serveur `fixture` attend une autorisation dans A et dans B. Les
    /// brouillons de A et B sont déjà commencés. Aucun sondage automatique, heure contrôlée.
    fn host(cx: &mut TestAppContext) -> Host {
        let mock = MockHarness::new(MockOptions { plan_decision: true, ..MockOptions::instant() });
        let presence_fixture = PresenceFixture::install(&mock, &[(A, vec![server("docs", McpStatus::Pending)]), (B, vec![])]);
        let auth_fixture = AuthFixture::install(&mock, &presence_fixture, &[A, B]);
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
                d.set_draft(B, Draft::text("Brouillon de B"), cx);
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
        Host { store, mock, auth_fixture, presence, auth, drafts }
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

    fn start(h: &Host, cx: &mut TestAppContext, task: &str) {
        h.auth.update(cx, |a, cx| a.start(task, FIXTURE_ID, cx).detach());
        cx.run_until_parked();
    }

    fn check(h: &Host, cx: &mut TestAppContext, task: &str) {
        h.auth.update(cx, |a, cx| a.check(task, cx).detach());
        cx.run_until_parked();
    }

    fn render(h: &Host, cx: &mut TestAppContext, task: &str, topic: &str, tone: &str) {
        let values = vec![("topic".to_string(), topic.to_string()), ("tone".to_string(), tone.to_string())];
        h.auth.update(cx, |a, cx| a.render(task, FIXTURE_NAME, "hello", values, cx).detach());
        cx.run_until_parked();
    }

    fn usable(h: &Host, cx: &mut TestAppContext, task: &str) -> Vec<String> {
        h.auth.update(cx, |a, cx| a.usable_prompts(task, cx).into_iter().map(|p| format!("{}:{}", p.server, p.name)).collect())
    }

    fn preview(h: &Host, cx: &mut TestAppContext, task: &str) -> Option<PreviewPhase> {
        h.auth.read_with(cx, |a, _| a.slot(task).and_then(|s| s.preview.as_ref()).map(|p| p.phase.clone()))
    }

    fn draft(h: &Host, cx: &mut TestAppContext, task: &str) -> String {
        h.drafts.read_with(cx, |d, _| d.draft(task).text)
    }

    /// Rien d'autre que les opérations MCP n'est parti : aucun envoi, aucun tour.
    fn only_mcp_calls(h: &Host) {
        for (method, _) in h.mock.calls() {
            assert!(method.starts_with("harness_mcp_"), "appel inattendu : {method}");
        }
    }

    /// L'état gardé et ses diagnostics ne montrent jamais le lien, l'URL de retour ni une erreur
    /// distante brute.
    fn no_secret(h: &Host, cx: &mut TestAppContext) {
        let shown = h.auth.read_with(cx, |a, _| format!("{:?}", a.slots()));
        for secret in ["state=fixture", "authorize", "callback", "redirect", "timed out", "missing required argument", "server not connected"] {
            assert!(!shown.contains(secret), "{secret} dans {shown}");
        }
    }

    /// Autorisé jusqu'à la relecture connectée, liste des prompts chargée.
    fn authorized(h: &Host, cx: &mut TestAppContext, task: &str) {
        load(h, cx, task);
        start(h, cx, task);
        let login = *h.auth_fixture.logins().last().unwrap();
        h.auth_fixture.complete(login);
        check(h, cx, task);
        assert_eq!(phase(h, cx, task), Some(AttemptPhase::Connected));
    }

    /// AC-38.1 et SC-038 : la connexion aboutie est relue (statut réel connecté), le prompt à deux
    /// arguments se rend avec le seul argument obligatoire, le texte se contrôle, puis une
    /// insertion volontaire l'ajoute au brouillon sans rien envoyer. Pas de double effet.
    #[gpui_kit::test]
    fn autorisation_aboutie_puis_insertion_sans_envoi(cx: &mut TestAppContext) {
        let h = host(cx);
        load(&h, cx, A);
        assert_eq!(kind(&h, cx, A), Some(McpStatusKind::NeedsAuth));
        assert!(h.store.read_with(cx, |s, _| McpAuthCapabilities::of(s).login));
        start(&h, cx, A);
        assert_eq!(h.mock.calls_to(LOGIN), [json!({"name": FIXTURE_ID, "taskId": A})]);
        assert_eq!(phase(&h, cx, A), Some(AttemptPhase::Waiting));
        let host_shown = h.auth.read_with(cx, |a, _| a.slot(A).and_then(|s| s.attempt.as_ref()).and_then(|t| t.link()).map(|l| l.host().to_string()));
        assert_eq!(host_shown.as_deref(), Some("auth.fixture.invalid"));
        // Encore en attente : relu, toujours en attente, aucun prompt.
        check(&h, cx, A);
        assert_eq!(phase(&h, cx, A), Some(AttemptPhase::Waiting));
        assert!(usable(&h, cx, A).is_empty());
        no_secret(&h, cx);
        // L'utilisateur termine dans son navigateur (le double), puis Inser relit.
        h.auth_fixture.complete(1);
        check(&h, cx, A);
        assert_eq!(phase(&h, cx, A), Some(AttemptPhase::Connected));
        assert_eq!(kind(&h, cx, A), Some(McpStatusKind::Connected), "statut réel relu");
        assert!(h.auth.read_with(cx, |a, _| a.slot(A).and_then(|s| s.attempt.as_ref()).unwrap().link().is_none()), "lien oublié");
        assert_eq!(h.mock.calls_to(PROMPTS), [json!({"taskId": A})]);
        assert_eq!(usable(&h, cx, A), ["fixture:hello"]);
        // Seul l'argument obligatoire : `tone` vide ne part pas.
        render(&h, cx, A, "oranges", "  ");
        assert_eq!(h.mock.calls_to(PROMPT), [json!({"taskId": A, "server": "fixture", "name": "hello", "arguments": {"topic": "oranges"}})]);
        assert_eq!(preview(&h, cx, A), Some(PreviewPhase::Ready("Read oranges locally.".into())));
        assert_eq!(draft(&h, cx, A), DRAFT, "l'aperçu ne touche pas le brouillon");
        // Insertion volontaire : ajoutée au brouillon, rien n'est envoyé.
        h.auth.update(cx, |a, cx| a.insert(A, cx)).unwrap();
        cx.run_until_parked();
        assert_eq!(draft(&h, cx, A), format!("{DRAFT}\n\nRead oranges locally."));
        assert!(h.store.read_with(cx, |s, _| s.queues.get(A).is_none_or(|q| q.items.is_empty())), "rien en file");
        assert_eq!(draft(&h, cx, B), "Brouillon de B");
        // Pas de double effet : l'aperçu est consommé.
        assert!(h.auth.update(cx, |a, cx| a.insert(A, cx)).is_err());
        assert_eq!(draft(&h, cx, A), format!("{DRAFT}\n\nRead oranges locally."));
        only_mcp_calls(&h);
        no_secret(&h, cx);
        // B n'a rien gagné : son serveur attend toujours.
        load(&h, cx, B);
        assert_eq!(kind(&h, cx, B), Some(McpStatusKind::NeedsAuth));
        assert!(usable(&h, cx, B).is_empty());
    }

    /// T189 : argument obligatoire manquant ; refus sans appel, nommé en anglais et en français.
    #[gpui_kit::test]
    fn argument_obligatoire_manquant(cx: &mut TestAppContext) {
        let h = host(cx);
        authorized(&h, cx, A);
        h.mock.clear_calls();
        render(&h, cx, A, " ", "doux");
        assert!(h.mock.calls_to(PROMPT).is_empty());
        let error = h.auth.read_with(cx, |a, _| a.slot(A).and_then(|s| s.form_error.clone())).unwrap();
        assert!(error.contains("topic"), "{error}");
        assert_eq!(preview(&h, cx, A), None);
        // Reprise : l'argument fourni, le facultatif aussi transmis.
        render(&h, cx, A, "pommes", "doux");
        assert_eq!(h.mock.calls_to(PROMPT)[0]["arguments"], json!({"topic": "pommes", "tone": "doux"}));
        assert!(h.auth.read_with(cx, |a, _| a.slot(A).unwrap().form_error.is_none()));
        let en = with_language(Language::English, || missing_text(&["topic"]));
        let fr = with_language(Language::French, || missing_text(&["topic"]));
        assert_ne!(en, fr);
        assert!(en.contains("topic") && fr.contains("topic") && fr.contains("obligatoire"), "{en} / {fr}");
    }

    /// AC-38.2 et SC-038 : annuler une tentative suivante ; le serveur reste non connecté, le
    /// lien obsolète n'est plus proposé ni relu, une fin tardive de l'ancienne tentative est
    /// ignorée ; une nouvelle tentative a son propre numéro.
    #[gpui_kit::test]
    fn annulation_et_lien_obsolete(cx: &mut TestAppContext) {
        let h = host(cx);
        load(&h, cx, A);
        start(&h, cx, A);
        h.auth.update(cx, |a, cx| a.cancel(A, cx).detach());
        cx.run_until_parked();
        assert_eq!(h.mock.calls_to(LOGIN_CANCEL), [json!({"login": 1})]);
        assert_eq!(phase(&h, cx, A), Some(AttemptPhase::Ended(AttemptEnd::Cancelled)));
        assert!(h.auth.read_with(cx, |a, _| a.slot(A).unwrap().attempt.as_ref().unwrap().link().is_none()));
        assert_eq!(kind(&h, cx, A), Some(McpStatusKind::NeedsAuth), "relu, toujours non connecté");
        // L'ancienne tentative ne se relit plus : aucun appel, aucun prompt.
        h.auth_fixture.complete(1);
        h.mock.clear_calls();
        check(&h, cx, A);
        assert!(h.mock.calls_to(LOGIN_STATUS).is_empty());
        assert!(usable(&h, cx, A).is_empty());
        no_secret(&h, cx);
        // Double clic sur « Annuler » : un seul effet.
        h.auth.update(cx, |a, cx| a.cancel(A, cx).detach());
        cx.run_until_parked();
        assert!(h.mock.calls_to(LOGIN_CANCEL).is_empty());
        // La fin tardive côté hôte n'a rien changé (tentative déjà annulée). Une révocation par
        // précaution n'en retire aucune ; puis une tentative neuve, au numéro distinct.
        load(&h, cx, A);
        h.auth.update(cx, |a, cx| a.dismiss(A, cx));
        h.auth.update(cx, |a, cx| a.revoke(A, FIXTURE_ID, cx).detach());
        cx.run_until_parked();
        assert_eq!(kind(&h, cx, A), Some(McpStatusKind::NeedsAuth));
        start(&h, cx, A);
        assert_eq!(h.auth_fixture.logins(), [1, 2]);
        assert_eq!(phase(&h, cx, A), Some(AttemptPhase::Waiting));
        // Une seconde tentative pendant la première est refusée sans appel.
        h.mock.clear_calls();
        start(&h, cx, A);
        assert!(h.mock.calls_to(LOGIN).is_empty());
    }

    /// T189 : tentative expirée (délai local ou réponse de l'hôte) ; une seule annulation, aucune
    /// relance, serveur non connecté, aucun prompt.
    #[gpui_kit::test]
    fn tentative_expiree(cx: &mut TestAppContext) {
        let h = host(cx);
        load(&h, cx, A);
        start(&h, cx, A);
        h.auth.update(cx, |a, _| a.set_clock(|| 1_000 + 3_600_000));
        h.mock.clear_calls();
        check(&h, cx, A);
        assert!(h.mock.calls_to(LOGIN_STATUS).is_empty());
        assert_eq!(h.mock.calls_to(LOGIN_CANCEL), [json!({"login": 1})]);
        assert_eq!(phase(&h, cx, A), Some(AttemptPhase::Ended(AttemptEnd::Expired)));
        check(&h, cx, A);
        assert_eq!(h.mock.calls_to(LOGIN_CANCEL).len(), 1, "jamais rejouée");
        // L'hôte dit lui-même que la tentative a expiré.
        h.auth.update(cx, |a, cx| {
            a.set_clock(|| 1_000);
            a.dismiss(A, cx);
        });
        start(&h, cx, A);
        h.auth_fixture.fail(2, "authorization timed out after 300 s, redirect http://callback.fixture.invalid/oauth?code=x");
        check(&h, cx, A);
        assert_eq!(phase(&h, cx, A), Some(AttemptPhase::Ended(AttemptEnd::Expired)));
        assert_eq!(kind(&h, cx, A), Some(McpStatusKind::NeedsAuth));
        assert!(usable(&h, cx, A).is_empty());
        no_secret(&h, cx);
    }

    /// AC-38.2 : un autre serveur répond à la tentative ; elle est annulée une fois, rien n'est
    /// proposé, le serveur initial reste non connecté.
    #[gpui_kit::test]
    fn autre_serveur_repond(cx: &mut TestAppContext) {
        let h = host(cx);
        load(&h, cx, A);
        h.auth_fixture.answer_as("intrus");
        start(&h, cx, A);
        assert_eq!(phase(&h, cx, A), Some(AttemptPhase::Ended(AttemptEnd::OtherServer)));
        assert_eq!(h.mock.calls_to(LOGIN_CANCEL), [json!({"login": 1})]);
        assert!(h.auth.read_with(cx, |a, _| a.slot(A).unwrap().attempt.as_ref().unwrap().link().is_none()));
        load(&h, cx, A);
        assert_eq!(kind(&h, cx, A), Some(McpStatusKind::NeedsAuth));
        assert!(h.mock.calls_to(PROMPTS).is_empty());
    }

    type Pending = Arc<Mutex<Vec<oneshot::Sender<Result<Value, String>>>>>;

    fn held(mock: &MockHarness, method: &str) -> Pending {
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

    /// AC-38.3 et SC-038 : révocation pendant la préparation du prompt ; la liste est
    /// invalidée, la réponse tardive écartée, le brouillon initial intact. Après déconnexion la
    /// liste relue est vide ; la révocation n'est pas une déconnexion de tâche.
    #[gpui_kit::test]
    fn revocation_pendant_la_preparation(cx: &mut TestAppContext) {
        let h = host(cx);
        authorized(&h, cx, A);
        let gate = held(&h.mock, PROMPT);
        render(&h, cx, A, "oranges", "");
        assert_eq!(preview(&h, cx, A), Some(PreviewPhase::Rendering));
        h.auth.update(cx, |a, cx| a.revoke(A, FIXTURE_ID, cx).detach());
        cx.run_until_parked();
        assert_eq!(h.mock.calls_to(LOGOUT), [json!({"name": FIXTURE_ID, "taskId": A})]);
        assert!(h.mock.calls_to("harness_mcp_disconnect").is_empty(), "révoquer n'est pas déconnecter la tâche");
        h.auth.read_with(cx, |a, _| {
            let slot = a.slot(A).unwrap();
            assert!(slot.preview.is_none() && slot.prompts.is_none());
            assert_eq!(slot.invalidated, Some(Invalidation::Revoked));
        });
        // La réponse tardive arrive : écartée.
        release(&gate, Ok(json!({"text": "Read oranges locally."})));
        cx.run_until_parked();
        assert_eq!(preview(&h, cx, A), None);
        assert!(h.auth.update(cx, |a, cx| a.insert(A, cx)).is_err());
        assert_eq!(draft(&h, cx, A), DRAFT, "brouillon initial intact");
        assert_eq!(kind(&h, cx, A), Some(McpStatusKind::NeedsAuth), "statut relu après révocation");
        // Rouvrir : la liste relue est vide.
        h.auth.update(cx, |a, cx| a.load_prompts(A, cx).detach());
        cx.run_until_parked();
        assert!(usable(&h, cx, A).is_empty());
        assert_eq!(h.auth.read_with(cx, |a, _| a.slot(A).and_then(|s| s.prompts.as_ref()).map(|p| p.prompts.len())), Some(0));
        only_mcp_calls(&h);
    }

    /// AC-38.3 : le prompt échoue ; la liste est invalidée, l'erreur distante n'est pas montrée,
    /// le brouillon reste intact ; relire la liste reprend.
    #[gpui_kit::test]
    fn echec_du_prompt_invalide_la_liste(cx: &mut TestAppContext) {
        let h = host(cx);
        authorized(&h, cx, A);
        let gate = held(&h.mock, PROMPT);
        render(&h, cx, A, "oranges", "");
        release(&gate, Err("upstream 500: token=abc https://idp.example/x?code=zzz".to_string()));
        cx.run_until_parked();
        h.auth.read_with(cx, |a, _| {
            let slot = a.slot(A).unwrap();
            assert!(matches!(slot.preview.as_ref().map(|p| &p.phase), Some(PreviewPhase::Failed(_))));
            assert!(slot.prompts.is_none());
            assert_eq!(slot.invalidated, Some(Invalidation::PromptFailed));
        });
        let shown = h.auth.read_with(cx, |a, _| format!("{:?}", a.slots()));
        assert!(!shown.contains("abc") && !shown.contains("idp.example") && !shown.contains("500"), "{shown}");
        assert!(h.auth.update(cx, |a, cx| a.insert(A, cx)).is_err());
        assert_eq!(draft(&h, cx, A), DRAFT);
        h.auth.update(cx, |a, cx| a.load_prompts(A, cx).detach());
        cx.run_until_parked();
        assert_eq!(usable(&h, cx, A), ["fixture:hello"]);
    }

    /// Changement de compte pendant la relecture d'une tentative : elle est interrompue, la
    /// réponse tardive (« terminée ») est écartée, aucune liste n'est lue, rien n'est rejoué.
    #[gpui_kit::test]
    fn changement_de_compte_pendant_la_tentative(cx: &mut TestAppContext) {
        let h = host(cx);
        load(&h, cx, A);
        start(&h, cx, A);
        let gate = held(&h.mock, LOGIN_STATUS);
        check(&h, cx, A);
        h.store.update(cx, |s, cx| {
            s.tasks.get_mut(A).unwrap().account = Some("compte-2".into());
            s.changed(cx);
        });
        cx.run_until_parked();
        assert_eq!(phase(&h, cx, A), Some(AttemptPhase::Ended(AttemptEnd::Interrupted(StaleReason::AccountChanged))));
        assert!(h.auth.read_with(cx, |a, _| a.slot(A).unwrap().attempt.as_ref().unwrap().link().is_none()));
        release(&gate, Ok(json!({"login": 1, "server": "fixture", "url": "https://auth.fixture.invalid/", "registration": "registered", "state": {"status": "done"}})));
        cx.run_until_parked();
        assert_eq!(phase(&h, cx, A), Some(AttemptPhase::Ended(AttemptEnd::Interrupted(StaleReason::AccountChanged))), "réponse tardive écartée");
        assert!(h.mock.calls_to(PROMPTS).is_empty());
        assert_eq!(h.mock.calls_to(LOGIN_STATUS).len(), 1);
    }

    /// Changement de projet : l'aperçu prêt et la liste sont invalidés, l'insertion refusée ; puis
    /// profil Bash : aucune opération de session ne part.
    #[gpui_kit::test]
    fn changement_de_projet_puis_profil_bash(cx: &mut TestAppContext) {
        let h = host(cx);
        authorized(&h, cx, B);
        render(&h, cx, B, "oranges", "");
        assert!(matches!(preview(&h, cx, B), Some(PreviewPhase::Ready(_))));
        h.store.update(cx, |s, cx| {
            s.tasks.get_mut(B).unwrap().repo = "/projets/autre".into();
            s.changed(cx);
        });
        cx.run_until_parked();
        h.auth.read_with(cx, |a, _| {
            let slot = a.slot(B).unwrap();
            assert!(slot.preview.is_none() && slot.prompts.is_none());
            assert_eq!(slot.invalidated, Some(Invalidation::Stale(StaleReason::ProjectChanged)));
        });
        assert!(h.auth.update(cx, |a, cx| a.insert(B, cx)).is_err());
        assert_eq!(draft(&h, cx, B), "Brouillon de B");
        h.store.update(cx, |s, cx| {
            s.bash = true;
            s.changed(cx);
        });
        cx.run_until_parked();
        assert!(h.store.read_with(cx, |s, _| {
            let c = McpAuthCapabilities::of(s);
            !c.login && !c.prompts && !c.prompt && !c.logout && !c.cancel
        }));
        h.mock.clear_calls();
        h.auth.update(cx, |a, cx| a.dismiss(B, cx));
        start(&h, cx, B);
        h.auth.update(cx, |a, cx| a.load_prompts(B, cx).detach());
        h.auth.update(cx, |a, cx| a.revoke(B, FIXTURE_ID, cx).detach());
        cx.run_until_parked();
        assert!(h.mock.calls().is_empty(), "{:?}", h.mock.calls());
    }

    /// Protocole absent ou « méthode inconnue » : rien ne part ou l'état le dit, sans relance ;
    /// réponse de forme inattendue : état explicite, aucune valeur recopiée.
    #[gpui_kit::test]
    fn protocole_absent_ou_inconnu(cx: &mut TestAppContext) {
        let h = host(cx);
        load(&h, cx, A);
        h.store.update(cx, |s, _| {
            if let Some(m) = s.harness_methods.as_mut() {
                m.remove(LOGIN);
            }
        });
        start(&h, cx, A);
        assert!(h.mock.calls_to(LOGIN).is_empty());
        assert!(h.auth.read_with(cx, |a, _| a.slot(A).and_then(|s| s.notice.clone()).is_some_and(|n| n.contains("does not offer"))));
        h.store.update(cx, |s, _| {
            if let Some(m) = s.harness_methods.as_mut() {
                m.insert(LOGIN.into());
            }
        });
        h.mock.set_override(LOGIN, Some(Arc::new(|_, _| Box::pin(async { Err("unknown method: harness_mcp_login".to_string()) }))));
        start(&h, cx, A);
        assert_eq!(phase(&h, cx, A), Some(AttemptPhase::Ended(AttemptEnd::Unsupported)));
        assert_eq!(h.mock.calls_to(LOGIN).len(), 1);
        h.auth.update(cx, |a, cx| a.dismiss(A, cx));
        h.mock.set_override(LOGIN, Some(Arc::new(|_, _| Box::pin(async { Ok(json!({"login": "x", "url": "https://x.invalid/?state=fuite"})) }))));
        start(&h, cx, A);
        assert_eq!(phase(&h, cx, A), Some(AttemptPhase::Ended(AttemptEnd::Protocol)));
        assert!(!h.auth.read_with(cx, |a, _| format!("{:?}", a.slots())).contains("fuite"));
    }

    /// Insertion : un texte qui se lirait comme une commande est refusé ; l'annulation rend le
    /// brouillon exact, mais n'écrase jamais un brouillon retouché depuis.
    #[gpui_kit::test]
    fn insertion_annulable_sans_commande(cx: &mut TestAppContext) {
        let h = host(cx);
        let inserts = cx.update(PromptInserts::global);
        h.drafts.update(cx, |d, cx| d.set_draft(A, Draft::text(""), cx));
        let refused = inserts.update(cx, |i, cx| i.insert(A, FIXTURE_NAME, "hello", "/goal pause", cx));
        assert_eq!(refused, Err(PromptRefusal::LooksLikeCommand));
        assert_eq!(draft(&h, cx, A), "");
        h.drafts.update(cx, |d, cx| d.set_draft(A, Draft::text(DRAFT), cx));
        inserts.update(cx, |i, cx| i.insert(A, FIXTURE_NAME, "hello", "Read oranges locally.", cx)).unwrap();
        assert!(inserts.read_with(cx, |i, _| i.pending(A, &format!("{DRAFT}\n\nRead oranges locally.")).is_some()));
        assert!(inserts.update(cx, |i, cx| i.undo(A, cx)));
        assert_eq!(draft(&h, cx, A), DRAFT, "annulation : brouillon exact");
        inserts.update(cx, |i, cx| i.insert(A, FIXTURE_NAME, "hello", "Read oranges locally.", cx)).unwrap();
        h.drafts.update(cx, |d, cx| d.set_draft(A, Draft::text("retouché à la main"), cx));
        assert!(!inserts.update(cx, |i, cx| i.undo(A, cx)));
        assert_eq!(draft(&h, cx, A), "retouché à la main");
        let en = with_language(Language::English, || PromptRefusal::LooksLikeCommand.text());
        let fr = with_language(Language::French, || PromptRefusal::LooksLikeCommand.text());
        assert_ne!(en, fr);
    }
}
