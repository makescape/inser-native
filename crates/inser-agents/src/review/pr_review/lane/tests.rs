//! US16 · Raccord produit : accord par avis figé, journal du profil, deux profils, double clic,
//! réponses tardives, aperçu expiré, reprise après perte de l'accusé. Transport doublé en
//! mémoire (aucun `gh`, aucun réseau) ; journal réel d'I40-A02 dans un dossier temporaire neuf.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::Path;

use futures::channel::oneshot;
use gpui_kit::TestAppContext;
use inser_core::i18n::{Language, with_language};
use inser_core::session_panel::pr_discussions::DiscussionKey;
use inser_core::session_panel::pr_link::PrRef;
use inser_core::session_panel::pr_review::journal::{JOURNAL_DIR, JOURNAL_VERSION, JournalEntry};
use inser_core::session_panel::pr_review::{NoteAnchor, NoteSide, PublicNote, Receipt, ReviewEvent, ReviewPreview, Scope};

use super::*;

const PRIVATE: &str = "PRIVATE-AGENT-NOTE never public";
const A: &str = "kernel-aaaa";
const B: &str = "kernel-bbbb";

fn head() -> String {
    format!("1212aaa{}", "2".repeat(33))
}

fn scope(profile: &str) -> Scope {
    let key = DiscussionKey::new(PrRef::github("acme", "app", 12).expect("PR"), "synth-user", &head()).expect("clé");
    Scope::new(&key, "main", "task-a", profile).expect("portée")
}

fn current(profile: &str) -> Current {
    Current { session: "task-a".into(), profile: profile.into() }
}

fn anchor(line: u32) -> NoteAnchor {
    NoteAnchor { path: "src/App.tsx".into(), side: NoteSide::Right, start_line: None, line }
}

type Outcome = (Intent, Result<(), Refusal>);

/// Transport en mémoire : garde ce qu'il reçoit et ne rend un résultat que lorsque le test le
/// décide (envoi en vol, réponse tardive, perte).
struct MemoryPort {
    writes: Result<(), String>,
    runs: RefCell<Vec<(Intent, Consent, Current)>>,
    waiting: RefCell<VecDeque<(Intent, oneshot::Sender<Outcome>)>>,
    rechecks: RefCell<Vec<String>>,
    recheck_answers: RefCell<VecDeque<Result<Intent, Refusal>>>,
}

impl MemoryPort {
    fn new(writes: Result<(), String>) -> Rc<Self> {
        Rc::new(Self {
            writes,
            runs: RefCell::default(),
            waiting: RefCell::default(),
            rechecks: RefCell::default(),
            recheck_answers: RefCell::default(),
        })
    }

    /// Termine le plus ancien envoi en vol.
    fn finish(&self, state: impl FnOnce(&Intent) -> Result<IntentState, Refusal>) {
        let (mut intent, tx) = self.waiting.borrow_mut().pop_front().expect("un envoi en vol");
        let result = match state(&intent) {
            Ok(s) => {
                intent.state = s;
                Ok(())
            }
            Err(r) => Err(r),
        };
        let _ = tx.send((intent, result));
    }
}

impl PublicPort for MemoryPort {
    fn kind(&self) -> PortKind {
        PortKind::Double
    }

    fn writes(&self) -> Result<(), String> {
        self.writes.clone()
    }

    fn execute(&self, _: &App, run: Run) -> LocalBoxFuture<'static, Outcome> {
        self.runs.borrow_mut().push((run.intent.clone(), run.consent.clone(), run.current.clone()));
        let (tx, rx) = oneshot::channel();
        self.waiting.borrow_mut().push_back((run.intent.clone(), tx));
        let fallback = run.intent;
        Box::pin(async move { rx.await.unwrap_or((fallback, Err(Refusal::Busy))) })
    }

    fn recheck(&self, _: &App, _: Arc<Journal>, intent_id: String, _: i64) -> LocalBoxFuture<'static, Result<Intent, Refusal>> {
        self.rechecks.borrow_mut().push(intent_id);
        let answer = self.recheck_answers.borrow_mut().pop_front().unwrap_or(Err(Refusal::ReadFailed("no answer".into())));
        Box::pin(std::future::ready(answer))
    }
}

fn setup(cx: &mut TestAppContext, port: &Rc<MemoryPort>, root: Option<&Path>) -> Entity<PublicReviews> {
    let dyn_port: Rc<dyn PublicPort> = port.clone();
    let root = root.map(Path::to_path_buf);
    cx.update(|cx| PublicReviews::install(cx, dyn_port, root))
}

fn open(store: &Entity<PublicReviews>, profile: &str, cx: &mut TestAppContext) {
    store.update(cx, |s, cx| s.ensure_profile(profile, cx));
    cx.run_until_parked();
}

fn desk<T>(store: &Entity<PublicReviews>, profile: &str, cx: &mut TestAppContext, f: impl FnOnce(&mut Desk) -> T) -> T {
    store.update(cx, |s, cx| s.update_desk(profile, cx, f)).expect("bureau ouvert")
}

fn read<T>(store: &Entity<PublicReviews>, profile: &str, cx: &mut TestAppContext, f: impl FnOnce(&ProfileDesk) -> T) -> T {
    store.read_with(cx, |s, _| f(s.profile(profile).expect("bureau ouvert")))
}

/// Deux notes pour GitHub, un verdict « changements demandés » et son aperçu.
fn prepared(store: &Entity<PublicReviews>, profile: &str, cx: &mut TestAppContext) -> (Shown, PublicAction) {
    let key = scope(profile).key();
    let now = crate::now_ms();
    desk(store, profile, cx, |d| {
        d.add_note(&key, anchor(2), "Rename this.");
        d.add_note(&key, anchor(7), "Add a test here.");
        d.set_body(&key, "Please address both notes.");
        d.set_event(&key, Some(ReviewEvent::RequestChanges));
        let p = d.preview_review(&key, scope(profile), now).expect("aperçu");
        let action = d.pending(&p.id).cloned().expect("en attente");
        (Shown::of(&p.id, &action, true), action)
    })
}

fn receipt(intent: &Intent) -> Receipt {
    let notes = match &intent.action {
        PublicAction::Review(p) => p.notes.iter().enumerate().map(|(i, n)| (n.id.clone(), 11 + i as u64)).collect(),
        _ => vec![],
    };
    Receipt { remote_id: "9001".into(), url: "https://github.com/acme/app/pull/12#pullrequestreview-9001".into(), notes, at_ms: 3 }
}

/// Une entrée laissée par une session précédente, telle que le journal l'écrit.
fn plant(root: &Path, profile: &str, intent: &Intent) {
    let dir = root.join(profile).join(JOURNAL_DIR).join("entries");
    std::fs::create_dir_all(&dir).expect("dossier");
    let digest = action_digest(&intent.action);
    let entry = JournalEntry {
        version: JOURNAL_VERSION,
        profile: profile.into(),
        digest,
        consent: Consent::grant("preview-old", &intent.action, LIMITS_VERSION, 1),
        intent: intent.clone(),
        begun_at_ms: 1,
        updated_at_ms: 1,
        head_after: None,
    };
    std::fs::write(dir.join(format!("{}.json", intent.id)), serde_json::to_vec_pretty(&entry).expect("json")).expect("écriture");
}

fn files_contain(dir: &Path, needle: &str) -> bool {
    let Ok(items) = std::fs::read_dir(dir) else { return false };
    items.flatten().any(|e| {
        let p = e.path();
        if p.is_dir() { files_contain(&p, needle) } else { std::fs::read_to_string(&p).is_ok_and(|t| t.contains(needle)) }
    })
}

#[test]
fn un_profil_fiable_est_exige_pour_ecrire() {
    assert_eq!(trusted(true, true, true, true, A.into()), Some(A.into()));
    assert_eq!(trusted(true, true, false, false, "kernel".into()), Some("kernel".into()), "profil fictif du harness simulé");
    assert_eq!(trusted(true, true, true, false, "kernel".into()), None, "vrai harness sans dossier annoncé");
    assert_eq!(trusted(false, true, true, true, A.into()), None);
    assert_eq!(trusted(true, false, true, true, A.into()), None);
    assert_eq!(trusted(true, true, true, true, "../autre".into()), None);
    assert!(!valid_profile("") && !valid_profile("a/b") && valid_profile("bash"));
}

#[gpui_kit::test]
fn le_harness_simule_sans_recette_n_utilise_jamais_le_vrai_transport(cx: &mut TestAppContext) {
    // Sans cœur (tests, exemples) : harness simulé, la recette exige `automation`.
    let port = cx.update(|cx| default_port(cx));
    assert_eq!(port.kind(), PortKind::Off);
    assert!(port.writes().is_err());
    let dir = tempfile::tempdir().expect("dossier");
    let store = cx.update(|cx| PublicReviews::install(cx, port, Some(dir.path().to_path_buf())));
    open(&store, "kernel", cx);
    assert!(read(&store, "kernel", cx, |p| matches!(p.journal, JournalState::Unavailable(Refusal::TransportRefused(_)))));
    assert!(std::fs::read_dir(dir.path()).expect("lecture").next().is_none(), "aucun journal ouvert sans transport qui écrit");
    let (shown, _) = prepared(&store, "kernel", cx);
    let refused = store.update(cx, |s, cx| s.publish("kernel", &shown, current("kernel"), cx));
    assert!(matches!(refused, Err(LaneRefusal::Core(Refusal::TransportRefused(_)))), "{refused:?}");
}

#[gpui_kit::test]
fn ac_16_1_l_accord_porte_sur_l_avis_affiche_et_le_brouillon_prive_reste_local(cx: &mut TestAppContext) {
    use crate::compose::drafts::{Draft, DraftsStore};
    use crate::compose::storage::{LocalStore, set_local_store};
    use crate::persist::{Storage, set_storage};
    cx.update(|cx| {
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        DraftsStore::global(cx).update(cx, |d, _| {
            d.drafts.insert("task-a".into(), Draft::text(PRIVATE));
        });
    });
    let dir = tempfile::tempdir().expect("dossier");
    let port = MemoryPort::new(Ok(()));
    let store = setup(cx, &port, Some(dir.path()));
    open(&store, A, cx);
    assert!(read(&store, A, cx, |p| matches!(p.journal, JournalState::Ready(_))));
    assert!(dir.path().join(A).join(JOURNAL_DIR).is_dir(), "journal dans le dossier du profil");
    let (shown, action) = prepared(&store, A, cx);
    store.update(cx, |s, cx| s.publish(A, &shown, current(A), cx)).expect("lancée");
    let runs = port.runs.borrow().clone();
    assert_eq!(runs.len(), 1);
    let (intent, consent, cur) = &runs[0];
    // L'accord porte exactement sur l'action rendue : même empreinte, même aperçu, limite montrée.
    assert_eq!(intent.action, action);
    assert_eq!(consent.digest, action_digest(&intent.action));
    assert_eq!(consent.preview_id, shown.preview_id);
    assert_eq!(consent.limits_version, LIMITS_VERSION);
    assert_eq!(consent.account, "synth-user");
    assert!(consent.refusal(&intent.action, consent.granted_at_ms).is_none());
    assert_eq!(cur, &current(A));
    let PublicAction::Review(p) = &intent.action else { panic!("revue attendue") };
    assert_eq!((p.event, p.notes.len(), p.scope.account.as_str()), (ReviewEvent::RequestChanges, 2, "synth-user"));
    let json = serde_json::to_string(&(intent, consent)).expect("json");
    assert!(!json.contains(PRIVATE));
    port.finish(|i| Ok(IntentState::Confirmed { receipt: receipt(i) }));
    cx.run_until_parked();
    let key = scope(A).key();
    read(&store, A, cx, |p| {
        assert!(p.desk.draft(&key).expect("brouillon").notes.is_empty(), "notes publiées retirées");
        assert!(matches!(p.desk.intents_for(&key)[0].state, IntentState::Confirmed { .. }));
        assert!(!p.launched(&shown.preview_id));
    });
    assert_eq!(cx.update(|cx| DraftsStore::global(cx).read(cx).draft("task-a")).text, PRIVATE);
    assert!(!files_contain(dir.path(), PRIVATE), "rien de privé sur le disque du journal");
}

#[gpui_kit::test]
fn un_double_clic_ou_une_seconde_fenetre_ne_lance_qu_un_envoi(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("dossier");
    let port = MemoryPort::new(Ok(()));
    let store = setup(cx, &port, Some(dir.path()));
    open(&store, A, cx);
    let (shown, _) = prepared(&store, A, cx);
    store.update(cx, |s, cx| s.publish(A, &shown, current(A), cx)).expect("lancée");
    assert_eq!(store.update(cx, |s, cx| s.publish(A, &shown, current(A), cx)), Err(LaneRefusal::Launched));
    // Pendant l'envoi, un autre aperçu de la même PR ne peut pas être figé.
    let key = scope(A).key();
    let now = crate::now_ms();
    let busy = desk(&store, A, cx, |d| d.preview_resolve(&key, scope(A), "PRRT_demo1", now));
    assert_eq!(busy, Err(DeskRefusal::Busy));
    assert_eq!(port.runs.borrow().len(), 1);
    port.finish(|_| Ok(IntentState::Unknown { reason: "lost".into(), absent_reads: 0 }));
    cx.run_until_parked();
    assert_eq!(store.update(cx, |s, cx| s.publish(A, &shown, current(A), cx)), Err(LaneRefusal::Desk(DeskRefusal::Used)));
    assert_eq!(port.runs.borrow().len(), 1, "jamais deux envois du même avis");
}

#[gpui_kit::test]
fn un_accord_inexact_expire_ou_d_une_autre_session_ne_lance_rien(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("dossier");
    let port = MemoryPort::new(Ok(()));
    let store = setup(cx, &port, Some(dir.path()));
    open(&store, A, cx);
    let (shown, action) = prepared(&store, A, cx);
    let mut other = shown.clone();
    other.digest = "0".repeat(64);
    assert_eq!(store.update(cx, |s, cx| s.publish(A, &other, current(A), cx)), Err(LaneRefusal::Core(Refusal::ConsentMismatch)));
    let hidden = Shown::of(&shown.preview_id, &action, false);
    assert_eq!(store.update(cx, |s, cx| s.publish(A, &hidden, current(A), cx)), Err(LaneRefusal::Core(Refusal::LimitsNotShown)));
    let elsewhere = Current { session: "task-b".into(), profile: A.into() };
    assert_eq!(store.update(cx, |s, cx| s.publish(A, &shown, elsewhere, cx)), Err(LaneRefusal::Core(Refusal::ScopeMismatch)));
    assert_eq!(store.update(cx, |s, cx| s.publish(A, &shown, current(B), cx)), Err(LaneRefusal::Core(Refusal::ScopeMismatch)));
    // Un aperçu figé il y a plus longtemps que la validité d'un accord est retiré.
    let key = scope(A).key();
    let old = crate::now_ms() - CONSENT_TTL_MS - 1_000;
    let stale = desk(&store, A, cx, |d| {
        d.set_body(&key, "Changed.");
        let p = d.preview_review(&key, scope(A), old).expect("aperçu");
        Shown::of(&p.id, d.pending(&p.id).expect("en attente"), true)
    });
    assert_eq!(store.update(cx, |s, cx| s.publish(A, &stale, current(A), cx)), Err(LaneRefusal::Core(Refusal::ConsentExpired)));
    assert!(read(&store, A, cx, |p| p.desk.pending(&stale.preview_id).is_none()));
    // L'ancien aperçu a été périmé par l'édition : refusé comme tel.
    assert_eq!(store.update(cx, |s, cx| s.publish(A, &shown, current(A), cx)), Err(LaneRefusal::Desk(DeskRefusal::Stale)));
    assert!(port.runs.borrow().is_empty());
    for r in [LaneRefusal::NoProfile, LaneRefusal::Launched] {
        let en = with_language(Language::English, || r.text());
        let fr = with_language(Language::French, || r.text());
        assert!(!en.is_empty() && en != fr);
    }
}

#[gpui_kit::test]
fn deux_profils_ne_partagent_ni_brouillon_ni_apercu_ni_journal(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("dossier");
    let port = MemoryPort::new(Ok(()));
    let store = setup(cx, &port, Some(dir.path()));
    open(&store, A, cx);
    open(&store, B, cx);
    let (shown_a, _) = prepared(&store, A, cx);
    read(&store, B, cx, |p| {
        assert!(p.desk.draft(&scope(A).key()).is_none() && p.desk.draft(&scope(B).key()).is_none());
        assert!(p.desk.pending(&shown_a.preview_id).is_none());
    });
    // L'aperçu d'un profil n'existe pas dans l'autre : rien ne part.
    assert_eq!(store.update(cx, |s, cx| s.publish(B, &shown_a, current(B), cx)), Err(LaneRefusal::Desk(DeskRefusal::Stale)));
    assert_eq!(store.update(cx, |s, cx| s.publish("kernel-cccc", &shown_a, current("kernel-cccc"), cx)), Err(LaneRefusal::NoProfile));
    assert!(port.runs.borrow().is_empty());
    assert!(dir.path().join(A).join(JOURNAL_DIR).is_dir() && dir.path().join(B).join(JOURNAL_DIR).is_dir());
}

#[gpui_kit::test]
fn sans_dossier_de_profil_fiable_aucune_ecriture(cx: &mut TestAppContext) {
    let port = MemoryPort::new(Ok(()));
    let store = setup(cx, &port, None);
    // Sans dossier imposé, le test ne doit pas toucher aux données de l'application.
    store.update(cx, |s, _| s.root = Some(std::path::PathBuf::from("relatif/public-review")));
    open(&store, A, cx);
    assert!(read(&store, A, cx, |p| matches!(p.journal, JournalState::Unavailable(Refusal::StorageUnavailable(_)))));
    assert!(read(&store, A, cx, |p| p.writes().is_err()));
    let (shown, _) = prepared(&store, A, cx);
    assert!(matches!(store.update(cx, |s, cx| s.publish(A, &shown, current(A), cx)), Err(LaneRefusal::Core(Refusal::StorageUnavailable(_)))));
    assert!(port.runs.borrow().is_empty());
    assert!(!std::path::Path::new("relatif").exists());
}

#[gpui_kit::test]
fn ac_16_3_au_retour_le_serveur_est_relu_une_fois_et_rien_n_est_renvoye(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("dossier");
    let port = MemoryPort::new(Ok(()));
    // Une revue partie avant l'arrêt d'Inser, sans reçu : « en cours » sur le disque.
    let mut lost = Intent::new("intent-1-1-1", PublicAction::Resolve { scope: scope(A), thread_id: "PRRT_demo1".into() }, 1);
    lost.state = IntentState::Sending;
    plant(dir.path(), A, &lost);
    let store = setup(cx, &port, Some(dir.path()));
    open(&store, A, cx);
    let key = scope(A).key();
    read(&store, A, cx, |p| {
        let shown = p.desk.intents_for(&key);
        assert_eq!(shown.len(), 1);
        assert!(matches!(shown[0].state, IntentState::Unknown { .. }), "un envoi interrompu se lit « À vérifier »");
    });
    // Un nouvel avis sur la PR est refusé tant que c'est incertain.
    let now = crate::now_ms();
    assert!(matches!(desk(&store, A, cx, |d| d.preview_reopen(&key, scope(A), "PRRT_demo2", now)), Err(DeskRefusal::Unverified(_))));
    // Retour sur la PR : une relecture, sans mutation ; elle ne trouve rien.
    let mut still = lost.clone();
    still.state = IntentState::Unknown { reason: "no trace".into(), absent_reads: 1 };
    port.recheck_answers.borrow_mut().push_back(Ok(still));
    store.update(cx, |s, cx| s.recheck_uncertain(A, &key, cx));
    cx.run_until_parked();
    store.update(cx, |s, cx| s.recheck_uncertain(A, &key, cx));
    cx.run_until_parked();
    assert_eq!(port.rechecks.borrow().as_slice(), ["intent-1-1-1"], "relue une seule fois d'office");
    assert!(port.runs.borrow().is_empty(), "jamais renvoyée");
    // Une seule relecture sans trace ne suffit pas pour la libérer : le journal le refuse.
    assert!(read(&store, A, cx, |p| !releasable(p.desk.intents_for(&key)[0])));
    store.update(cx, |s, cx| s.release(A, "intent-1-1-1", cx)).expect("demandée");
    cx.run_until_parked();
    read(&store, A, cx, |p| {
        assert!(p.desk.blocking(&key).is_some(), "toujours bloquante");
        assert_eq!(p.notice(&key), Some(Refusal::StillUnverified.text().as_str()));
    });
    // Une relecture explicite retrouve la résolution : elle apparaît une seule fois.
    let mut found = lost.clone();
    found.state = IntentState::Confirmed { receipt: Receipt { remote_id: "PRRT_demo1".into(), url: String::new(), notes: vec![], at_ms: 4 } };
    port.recheck_answers.borrow_mut().push_back(Ok(found));
    store.update(cx, |s, cx| s.recheck(A, "intent-1-1-1", cx)).expect("relecture");
    cx.run_until_parked();
    read(&store, A, cx, |p| {
        assert_eq!(p.desk.intents_for(&key).len(), 1);
        assert!(matches!(p.desk.intents_for(&key)[0].state, IntentState::Confirmed { .. }));
        assert!(p.desk.blocking(&key).is_none());
        assert!(p.notice(&key).is_none());
    });
    assert!(port.runs.borrow().is_empty());
}

#[gpui_kit::test]
fn une_reponse_refusee_avant_tout_effet_ne_bloque_pas_et_le_journal_est_relu(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("dossier");
    let port = MemoryPort::new(Ok(()));
    let store = setup(cx, &port, Some(dir.path()));
    open(&store, A, cx);
    let (shown, _) = prepared(&store, A, cx);
    store.update(cx, |s, cx| s.publish(A, &shown, current(A), cx)).expect("lancée");
    // Une autre fenêtre ou un autre processus a laissé une action incertaine sur la PR.
    let mut other = Intent::new("intent-9-9-9", PublicAction::Resolve { scope: scope(A), thread_id: "PRRT_demo1".into() }, 1);
    other.state = IntentState::Unknown { reason: "lost".into(), absent_reads: 0 };
    plant(dir.path(), A, &other);
    port.finish(|_| Err(Refusal::Unresolved("https://github.com/acme/app/pull/12".into())));
    cx.run_until_parked();
    let key = scope(A).key();
    read(&store, A, cx, |p| {
        let states: Vec<&IntentState> = p.desk.intents_for(&key).into_iter().map(|i| &i.state).collect();
        assert!(states.iter().any(|s| matches!(s, IntentState::Refused { refusals, .. } if matches!(refusals[0], Refusal::Unresolved(_)))));
        assert!(states.iter().any(|s| matches!(s, IntentState::Unknown { .. })), "l'action incertaine du journal est montrée");
        assert_eq!(p.desk.blocking(&key).map(|i| i.id.as_str()), Some("intent-9-9-9"));
    });
}

/// Libérée depuis une fiche GitLab, l'action parle de GitLab, même écrite par un travail de fond.
#[gpui_kit::test]
fn une_action_liberee_nomme_sa_forge(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("dossier");
    let port = MemoryPort::new(Ok(()));
    let key = DiscussionKey::new(PrRef::gitlab("gitlab.exemple.org", "equipe/outils/app", 5).expect("MR"), "relecteur", &head()).expect("clé");
    let scope = Scope::new(&key, "main", "task-a", A).expect("portée");
    let mut lost = Intent::new("intent-2-2-2", PublicAction::Resolve { scope: scope.clone(), thread_id: "1".repeat(40) }, 1);
    lost.state = IntentState::Unknown { reason: "sans trace".into(), absent_reads: RELEASE_AFTER_ABSENT_READS };
    plant(dir.path(), A, &lost);
    let store = setup(cx, &port, Some(dir.path()));
    open(&store, A, cx);
    forge::speak(forge::ForgeKind::GitLab);
    store.update(cx, |s, cx| s.release(A, "intent-2-2-2", cx)).expect("demandée");
    // Un autre fil d'exécution ne sait rien de l'écran ; ici, le même fil a changé de forge.
    forge::speak(forge::ForgeKind::GitHub);
    cx.run_until_parked();
    read(&store, A, cx, |p| {
        let IntentState::Failed { reason } = &p.desk.intents_for(&scope.key())[0].state else { panic!("libérée") };
        assert!(reason.contains("GitLab") && !reason.contains("GitHub"), "{reason}");
    });
}

fn lab_scope() -> Scope {
    let key = DiscussionKey::new(PrRef::gitlab("gitlab.exemple.org", "equipe/outils/app", 5).expect("MR"), "relecteur", &head()).expect("clé");
    Scope::new(&key, "main", "task-a", A).expect("portée")
}

/// Une revue telle que la laisse un Inser fermé pendant la vérification : « préparée » sur le disque.
fn left_prepared(id: &str, scope: Scope) -> Intent {
    let notes = vec![PublicNote { id: "note-1-1-1".into(), anchor: anchor(2), body: "Renomme ceci.".into() }];
    Intent::new(id, PublicAction::Review(ReviewPreview { id: "preview-old".into(), scope, event: ReviewEvent::Comment, body: "Deux remarques.".into(), notes, created_at_ms: 1 }), 1)
}

thread_local! {
    pub(super) static COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn aucune_recherche_de_remplacement_pour_les_intentions_envoyees() {
    let mut profile = ProfileDesk::new(MemoryPort::new(Ok(())), JournalState::Opening);
    let mut ledger = Ledger::default();
    for id in ["i1", "i2", "i3"] {
        let mut sent = left_prepared(id, scope(A));
        sent.state = IntentState::Confirmed { receipt: receipt(&sent) };
        ledger.intents.push(sent);
    }
    COMPARISONS.set(0);
    profile.adopt(ledger);
    assert_eq!(COMPARISONS.get(), 0);
}

/// Le verdict, le message et les notes du brouillon.
fn draft_of(store: &Entity<PublicReviews>, key: &str, cx: &mut TestAppContext) -> (Option<ReviewEvent>, String, Vec<String>) {
    read(store, A, cx, |p| p.desk.draft(key).map(|d| (d.event, d.body.clone(), d.notes.iter().map(|n| n.body.clone()).collect())).unwrap_or_default())
}

/// La fiche restée sur « Envoi » se débloque : rien n'est parti, le texte revient, et rien ne repart seul.
#[gpui_kit::test]
fn une_revue_jamais_partie_redevient_modifiable_avec_son_texte(cx: &mut TestAppContext) {
    for scope in [scope(A), lab_scope()] {
        let (dir, key) = (tempfile::tempdir().expect("dossier"), scope.key());
        let port = MemoryPort::new(Ok(()));
        plant(dir.path(), A, &left_prepared("intent-1", scope.clone()));
        let store = setup(cx, &port, Some(dir.path()));
        open(&store, A, cx);
        store.update(cx, |s, cx| s.recheck_uncertain(A, &key, cx));
        cx.run_until_parked();
        read(&store, A, cx, |p| {
            assert!(p.desk.blocking(&key).is_none(), "{:?}", p.desk.blocking(&key));
            assert!(matches!(p.desk.intents_for(&key)[0].state, IntentState::Failed { .. }));
        });
        assert_eq!(draft_of(&store, &key, cx), (Some(ReviewEvent::Comment), "Deux remarques.".into(), vec!["Renomme ceci.".into()]));
        assert!(port.runs.borrow().is_empty() && port.rechecks.borrow().is_empty(), "ni envoi, ni lecture de la forge");
        // Un geste, un aperçu, un seul envoi.
        let now = crate::now_ms();
        let shown = desk(&store, A, cx, |d| {
            let p = d.preview_review(&key, scope.clone(), now).expect("aperçu");
            Shown::of(&p.id, d.pending(&p.id).expect("en attente"), true)
        });
        store.update(cx, |s, cx| s.publish(A, &shown, current(A), cx)).expect("lancée");
        assert_eq!(port.runs.borrow().len(), 1);
    }
}

/// Le texte rendu n'écrase pas ce qui est déjà saisi, et une revue refaite depuis ne revient pas. Une réponse revient aussi.
#[gpui_kit::test]
fn le_texte_rendu_complete_le_brouillon_sans_l_ecraser(cx: &mut TestAppContext) {
    let key = scope(A).key();
    let (dir, port) = (tempfile::tempdir().expect("dossier"), MemoryPort::new(Ok(())));
    plant(dir.path(), A, &left_prepared("intent-1", scope(A)));
    let reply = PublicAction::Reply { scope: scope(A), thread_id: "PRRT_demo1".into(), comment_id: 701, body: "Fait.".into() };
    plant(dir.path(), A, &Intent::new("intent-2", reply, 1));
    let store = setup(cx, &port, Some(dir.path()));
    // Saisi avant que le journal ne soit ouvert.
    store.update(cx, |s, cx| s.ensure_profile(A, cx));
    desk(&store, A, cx, |d| {
        d.set_body(&key, "Mon message.");
        d.add_note(&key, anchor(7), "Ma note.");
    });
    cx.run_until_parked();
    assert_eq!(draft_of(&store, &key, cx), (Some(ReviewEvent::Comment), "Mon message.".into(), vec!["Ma note.".into(), "Renomme ceci.".into()]));
    assert_eq!(read(&store, A, cx, |p| p.desk.draft(&key).and_then(|d| d.replies.get("PRRT_demo1").cloned())), Some("Fait.".to_string()));

    let (dir, port) = (tempfile::tempdir().expect("dossier"), MemoryPort::new(Ok(())));
    plant(dir.path(), A, &left_prepared("intent-1", scope(A)));
    let mut redone = left_prepared("intent-2", scope(A));
    redone.state = IntentState::Confirmed { receipt: receipt(&redone) };
    plant(dir.path(), A, &redone);
    let store = setup(cx, &port, Some(dir.path()));
    open(&store, A, cx);
    assert_eq!(draft_of(&store, &key, cx), Default::default(), "déjà publiée");
}

/// Un autre Inser tient la PR : sa revue s'affiche « Envoi », sans lecture de la forge, puis son résultat arrive seul.
/// S'il s'arrête avant l'envoi, son texte revient ici.
#[gpui_kit::test]
fn la_revue_d_un_autre_inser_se_suit_jusqu_a_son_resultat(cx: &mut TestAppContext) {
    let key = scope(A).key();
    for finished in [true, false] {
        let (dir, port) = (tempfile::tempdir().expect("dossier"), MemoryPort::new(Ok(())));
        let mut other = left_prepared("intent-1", scope(A));
        plant(dir.path(), A, &other);
        // Une première lecture crée le fichier du verrou ; l'autre Inser le tient ensuite.
        open_journal(&dir.path().join(A), A).expect("journal");
        let locks = dir.path().join(A).join(JOURNAL_DIR).join("locks");
        let path = std::fs::read_dir(locks).expect("verrous").next().expect("un verrou").expect("lu").path();
        let held = std::fs::OpenOptions::new().read(true).write(true).open(path).expect("verrou");
        held.try_lock().expect("tenu");
        let store = setup(cx, &port, Some(dir.path()));
        open(&store, A, cx);
        for _ in 0..3 {
            store.update(cx, |s, cx| s.recheck_uncertain(A, &key, cx));
            cx.executor().advance_clock(WATCH_EVERY);
            cx.run_until_parked();
            assert_eq!(read(&store, A, cx, |p| p.desk.blocking(&key).map(|i| i.state.clone())), Some(IntentState::Prepared));
        }
        assert_eq!(draft_of(&store, &key, cx), Default::default(), "son texte reste le sien");
        assert!(port.rechecks.borrow().is_empty());
        if finished {
            other.state = IntentState::Confirmed { receipt: receipt(&other) };
            plant(dir.path(), A, &other);
        }
        held.unlock().expect("rendu");
        cx.executor().advance_clock(WATCH_EVERY);
        cx.run_until_parked();
        let state = read(&store, A, cx, |p| p.desk.intents_for(&key)[0].state.clone());
        if finished {
            assert_eq!(state, other.state);
            assert_eq!(draft_of(&store, &key, cx), Default::default());
        } else {
            assert!(matches!(state, IntentState::Failed { .. }), "{state:?}");
            assert_eq!(draft_of(&store, &key, cx).1, "Deux remarques.");
        }
        assert!(port.runs.borrow().is_empty());
    }
}
