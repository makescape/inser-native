//! US03 · Réduire le contexte à la demande (T013, recette SC-003). Une session Claude au repos
//! mesure 900 sur 1 000 et porte un brouillon non envoyé. On compte chaque fois les appels de
//! réduction, d'arrêt et de départ ; le brouillon, le transcript affiché et les fichiers de la
//! session (témoin) ne changent jamais ; le gain n'est chiffré qu'entre deux mesures comparables ;
//! refus, réponse perdue ou coupure : rien n'est renvoyé seul, le journal est relu.

use std::sync::{Arc, Mutex};

use futures::channel::oneshot;
use gpui_kit::{AppContext, Entity, TestAppContext};
use serde_json::{Value, json};

use super::*;
use crate::compose::drafts::{Draft, DraftsStore};
use crate::compose::storage::{LocalStore, set_local_store};
use crate::harness::mock::{AfterCompaction, COMPACT_REFUSED, CompactReply, MockCompaction, MockHarness, MockOptions};
use crate::harness::*;
use crate::persist::{Storage, set_storage};
use crate::thread::context_usage::ContextUsage;

const DRAFT: &str = "brouillon non envoyé : garde l’API publique";
const CONTEXT_OFF: &str = "engine: the harness's compaction requires runtime.context for this task";

fn mock(cx: &mut TestAppContext) -> MockHarness {
    cx.update(harness_client).mock().cloned().expect("mock")
}

fn fresh(cx: &mut TestAppContext, compaction: Option<MockCompaction>) -> Entity<AgentsStore> {
    cx.update(|cx| {
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        let options = MockOptions { seed: Some(7), compaction, ..MockOptions::instant() };
        set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(options))));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link_retry_ms = 0;
            s.setup_poll_ms = 1;
            s.liveness_ms = None;
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    })
}

async fn connect(s: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    let t = s.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    t.await;
    cx.run_until_parked();
}

fn settle(cx: &mut TestAppContext) {
    for _ in 0..20 {
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_millis(5));
        cx.run_until_parked();
        mock(cx).settle();
        cx.run_until_parked();
    }
}

fn set_draft(cx: &mut TestAppContext, id: &str, text: &str) {
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(id, Draft::text(text), cx)));
}

fn draft(cx: &mut TestAppContext, id: &str) -> Draft {
    cx.update(|cx| DraftsStore::global(cx).read(cx).draft(id))
}

fn message(text: &str) -> ComposedMessage {
    ComposedMessage { text: text.into(), files: vec![], mode: None, choice: TurnChoice::default() }
}

/// Recette : une session Claude au repos après un tour, 900 sur 1 000, un brouillon non envoyé.
async fn idle_at_90(cx: &mut TestAppContext, compaction: Option<MockCompaction>) -> (Entity<AgentsStore>, String) {
    let s = fresh(cx, compaction);
    connect(&s, cx).await;
    let task = NewTask {
        repo: Some("C:/Projets/inser".into()),
        engine: "claude".into(),
        placement: Some(Placement::Worktree),
        mode: Some(PermissionMode::Auto),
        consigne: "Premier tour.".into(),
        ..Default::default()
    };
    let t = s.update(cx, |s, cx| s.start_task(task, cx));
    cx.run_until_parked();
    let id = t.await.expect("démarrée");
    settle(cx);
    mock(cx).record_context(&id, 900, 1_000).unwrap();
    set_draft(cx, &id, DRAFT);
    mock(cx).clear_calls();
    (s, id)
}

/// Ce qu'une réduction ne change jamais : brouillon, transcript affiché, fichiers de la session.
fn witness(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> (Draft, Vec<Entry>, Value) {
    let entries = s.read_with(cx, |s, _| s.logs.get(id).map(|l| l.entries.clone()).unwrap_or_default());
    let files = MockHarness::block_on(mock(cx).real_call("harness_changes", json!({"taskId": id}))).expect("fichiers lus");
    (draft(cx, id), entries, files)
}

/// Appels de réduction, d'arrêt et de départ.
fn counts(cx: &mut TestAppContext) -> (usize, usize, usize) {
    let m = mock(cx);
    let stops = m.calls_to("harness_stop").len() + m.calls_to("harness_interrupt").len();
    let starts = m.calls_to("harness_send").len() + m.calls_to("harness_start").len() + m.calls_to("harness_resume").len();
    (m.calls_to("harness_compact").len(), stops, starts)
}

fn attempt(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> CompactAttempt {
    s.read_with(cx, |s, _| s.compaction(id).cloned()).expect("tentative")
}

fn report(a: &CompactAttempt) -> CompactReport {
    match &a.phase {
        CompactPhase::Done(r) => r.as_ref().clone(),
        other => panic!("réduction attendue, état {other:?}"),
    }
}

fn offer(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> CompactOffer {
    s.read_with(cx, |s, _| s.compaction_offer(id))
}

fn request(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Result<(), String> {
    s.update(cx, |s, cx| s.request_compaction(id, cx))
}

#[gpui_kit::test]
async fn pi07_contexte_desactive_refus_localise_et_retenu_sur_le_seul_fil(cx: &mut TestAppContext) {
    use inser_core::i18n::{Language, with_language};
    let (s, id) = idle_at_90(cx, Some(MockCompaction::default())).await;
    mock(cx).set_override("harness_compact", Some(Arc::new(|_, _| Box::pin(async { Err(CONTEXT_OFF.into()) }))));
    let before = witness(&s, cx, &id);
    with_language(Language::French, || {
        assert_eq!(offer(&s, cx, &id), CompactOffer::Ready, "le moteur peut compacter par lui-même");
        request(&s, cx, &id).unwrap();
        settle(cx);
        let a = attempt(&s, cx, &id);
        let CompactPhase::Failed(reason) = a.phase else { panic!("refus attendu") };
        assert!(!reason.contains("engine:") && !reason.contains("requires"), "{reason}");
        assert!(reason.contains("runtime.context") && reason.contains("ce fil") && reason.contains("relanc"), "{reason}");
        assert!(!reason.contains("création") && !reason.contains("nouvelle session"), "{reason}");
        assert_eq!(a.before.unwrap().usage, ContextUsage { used: 900, total: Some(1_000) });
        assert_eq!(s.read_with(cx, |s, _| s.compaction_revision(&id)), 0);
        s.update(cx, |s, cx| s.dismiss_compaction(&id, cx));
        let CompactOffer::Unavailable(reason) = offer(&s, cx, &id) else { panic!("un refus structurel doit rester expliqué") };
        assert!(reason.contains("runtime.context") && reason.contains("ce fil") && reason.contains("relanc"), "{reason}");
        assert_eq!(request(&s, cx, &id), Err(reason));
    });
    let CompactOffer::Unavailable(en) = offer(&s, cx, &id) else { panic!("refus perdu") };
    assert!(en.contains("runtime.context") && en.contains("this thread") && en.contains("restart"), "{en}");
    assert!(!en.contains("when this session started") && !en.contains("new session"), "{en}");
    assert_eq!(counts(cx), (1, 0, 0));
    assert_eq!(witness(&s, cx, &id), before);
    s.update(cx, |s, _| {
        let mut other = s.tasks[&id].clone();
        other.task_id = "desk-other".into();
        s.tasks.insert(other.task_id.clone(), other);
        assert_eq!(s.compaction_offer("desk-other"), CompactOffer::Ready);
        let instance = s.tasks[&id].instance.clone();
        let model = s.meta.entry(id.clone()).or_default().model.replace("autre-modele".into());
        assert_eq!(s.compaction_offer(&id), CompactOffer::Ready);
        s.meta.get_mut(&id).unwrap().model = model;
        s.tasks.get_mut(&id).unwrap().instance = "second".into();
        assert_eq!(s.compaction_offer(&id), CompactOffer::Ready);
        let task = s.tasks.get_mut(&id).unwrap();
        task.instance = instance;
        task.engine = "grok".into();
        assert_eq!(s.compaction_offer(&id), CompactOffer::Ready);
        s.tasks.get_mut(&id).unwrap().engine = "claude".into();
        s.forget_compaction_link();
        assert_eq!(s.compaction_offer(&id), CompactOffer::Ready, "le nouvel hôte peut avoir changé");
    });
}

#[test]
fn pi07_seuls_les_refus_exacts_et_structurels_restent_indisponibles() {
    use inser_core::i18n::{Language, with_language};
    for (reason, fr) in [
        ("the agent is still working: wait for the end of the turn", "occupé"),
        ("compaction needs an open, idle session", "Ouvre la session"),
        ("engine: no completed Grok history to reduce", "aucun tour terminé"),
        ("engine: history too large for a safe compaction", "trop longue"),
        ("engine: summary too large", "trop long"),
        ("engine: recent exchanges too large", "trop longue"),
        ("task desk-a is compacting its context", "en cours"),
    ] {
        assert!(Restriction::from_error(reason).is_none());
        let en = refusal::known("desk-a", reason).unwrap();
        let message = with_language(Language::French, || refusal::known("desk-a", reason).unwrap());
        assert_ne!(en, message);
        assert!(message.contains(fr), "{message}");
    }
    assert!(Restriction::from_error("engine: this engine does not support the harness's compaction").is_some());
    assert!(Restriction::from_error(&format!("Erreur annexe {CONTEXT_OFF}")).is_none());
    assert!(Restriction::from_error(&format!("{CONTEXT_OFF} or retry later")).is_none());
    assert!(refusal::known("desk-b", "task desk-a is compacting its context").is_none());
}

#[gpui_kit::test]
async fn pi07_refus_temporaire_puis_reduction_native_sans_relance_automatique(cx: &mut TestAppContext) {
    let (s, id) = idle_at_90(cx, Some(MockCompaction::default())).await;
    mock(cx).set_override("harness_compact", Some(Arc::new(|_, _| Box::pin(async { Err("engine: summary too large".into()) }))));
    request(&s, cx, &id).unwrap();
    settle(cx);
    assert!(matches!(attempt(&s, cx, &id).phase, CompactPhase::Failed(reason) if reason.contains("too long")));
    assert_eq!(offer(&s, cx, &id), CompactOffer::Ready);
    assert_eq!(counts(cx), (1, 0, 0));
    mock(cx).set_override("harness_compact", None);
    request(&s, cx, &id).unwrap();
    settle(cx);
    assert!(matches!(attempt(&s, cx, &id).phase, CompactPhase::Done(_)));
    assert_eq!(counts(cx), (2, 0, 0));
    assert_eq!(draft(cx, &id).text, DRAFT);
}

#[gpui_kit::test]
async fn pi07_moteur_change_pendant_la_lecture_aucune_demande_automatique(cx: &mut TestAppContext) {
    let (s, id) = idle_at_90(cx, Some(MockCompaction::default())).await;
    request(&s, cx, &id).unwrap();
    s.update(cx, |s, _| s.tasks.get_mut(&id).unwrap().engine = "opencode".into());
    settle(cx);
    assert_eq!(counts(cx), (0, 0, 0));
    assert!(matches!(attempt(&s, cx, &id).phase, CompactPhase::Failed(reason) if reason.contains("engine or model changed")));
    assert_eq!(offer(&s, cx, &id), CompactOffer::Ready);
}

/// `harness_compact` fait son effet tout de suite, mais sa réponse attend `tx`.
fn held_answer(cx: &mut TestAppContext) -> oneshot::Sender<()> {
    let (tx, rx) = oneshot::channel::<()>();
    let gate = Arc::new(Mutex::new(Some(rx)));
    mock(cx).set_override("harness_compact", Some(Arc::new(move |params, m| {
        let effect = m.real_call("harness_compact", params);
        let rx = gate.lock().unwrap().take();
        Box::pin(async move {
            if let Some(rx) = rx {
                let _ = rx.await;
            }
            effect.await
        })
    })));
    tx
}

// AC-03.1 et recette (mesure) : 900 puis 400 sur 1 000 ; 500 libérés ; deux mesures datées à
// part ; une seule demande `{taskId}` ; aucun arrêt ni départ ; brouillon, transcript, fichiers intacts.
#[gpui_kit::test]
async fn ac_03_1_reduction_mesuree_gain_de_500_et_rien_d_autre_ne_change(cx: &mut TestAppContext) {
    let (s, id) = idle_at_90(cx, Some(MockCompaction::default())).await;
    assert_eq!(offer(&s, cx, &id), CompactOffer::Ready);
    let before = witness(&s, cx, &id);

    request(&s, cx, &id).expect("partie");
    assert_eq!(attempt(&s, cx, &id).phase, CompactPhase::Preparing, "la référence d'abord");
    assert!(s.read_with(cx, |s, _| s.compaction_in_flight(&id)));
    assert_eq!(offer(&s, cx, &id), CompactOffer::Busy);
    settle(cx);

    let a = attempt(&s, cx, &id);
    let r = report(&a);
    let b = a.before.clone().expect("mesure avant");
    let after = r.after.clone().expect("mesure après");
    assert_eq!((b.usage, after.usage), (ContextUsage { used: 900, total: Some(1_000) }, ContextUsage { used: 400, total: Some(1_000) }));
    assert_eq!(r.change, ContextChange::Freed(500));
    assert!(b.at_ms < r.mark.unwrap().at_ms && r.mark.unwrap().at_ms < after.at_ms, "deux dates distinctes");
    assert!(b.seq <= a.reference_seq && after.seq > a.reference_seq);
    assert_eq!(a.answer, Some(CompactAnswer::Accepted));
    assert_eq!(mock(cx).calls_to("harness_compact"), [json!({"taskId": id})]);
    assert_eq!(counts(cx), (1, 0, 0));
    assert_eq!(mock(cx).compacted().len(), 1);
    assert_eq!(witness(&s, cx, &id), before, "brouillon, transcript et fichiers intacts");
    assert_eq!(s.read_with(cx, |s, _| s.compaction_revision(&id)), 1, "les mesures d'avant sont caduques");
    // Une nouvelle réduction reste une décision de l'utilisateur.
    settle(cx);
    assert_eq!(counts(cx).0, 1);
    assert_eq!(offer(&s, cx, &id), CompactOffer::Ready);
}

// AC-03.3 (sans mesure) : réduite, aucune mesure après : inconnue, aucun gain, aucune autre réduction.
#[gpui_kit::test]
async fn ac_03_3_sans_mesure_apres_l_absence_est_explicite(cx: &mut TestAppContext) {
    let (s, id) = idle_at_90(cx, Some(MockCompaction { after: AfterCompaction::Unmeasured, ..MockCompaction::default() })).await;
    let before = witness(&s, cx, &id);
    request(&s, cx, &id).expect("partie");
    settle(cx);
    let a = attempt(&s, cx, &id);
    let r = report(&a);
    assert!(a.before.is_some() && r.mark.is_some() && r.log_read);
    assert_eq!((r.after, r.change), (None, ContextChange::Unknown));
    settle(cx);
    assert_eq!(counts(cx), (1, 0, 0), "aucune seconde réduction automatique");
    assert_eq!(witness(&s, cx, &id), before);
}

#[gpui_kit::test]
async fn dev_ins_177_premiere_mesure_tardive_du_meme_tour_sans_nouvelle_demande(cx: &mut TestAppContext) {
    let (s, id) = idle_at_90(cx, Some(MockCompaction { after: AfterCompaction::Unmeasured, ..Default::default() })).await;
    let before = witness(&s, cx, &id);
    request(&s, cx, &id).unwrap();
    settle(cx);
    let a = attempt(&s, cx, &id);
    let mark = report(&a).mark.unwrap();
    let marker = JournalEvent {
        task_id: id.clone(), kind: "engine.claude.context_compacted".into(),
        seq: mark.seq, ts_ms: mark.at_ms, turn: mark.turn, payload: Default::default(),
    };
    let sample = JournalEvent {
        seq: mark.seq + 2, ts_ms: mark.at_ms + 100, kind: "engine.claude.context".into(),
        payload: json!({"usedTokens": 400, "maxTokens": 1_000}).as_object().unwrap().clone(),
        ..marker.clone()
    };
    let reads = mock(cx).calls_to("harness_journal").len();
    s.update(cx, |s, cx| {
        let valid = [sample.clone(), marker.clone()];
        s.observe_compaction_measurements(&id, a.attempt + 1, &valid, cx);
        let task = s.tasks.get_mut(&id).unwrap();
        let instance = std::mem::replace(&mut task.instance, "other".into());
        s.observe_compaction_measurements(&id, a.attempt, &valid, cx);
        s.tasks.get_mut(&id).unwrap().instance = instance;
        s.observe_compaction_measurements(&id, a.attempt, std::slice::from_ref(&sample), cx);
        for event in [
            JournalEvent { ts_ms: mark.at_ms - 1, ..sample.clone() },
            JournalEvent { task_id: "autre".into(), ..sample.clone() },
        ] {
            s.observe_compaction_measurements(&id, a.attempt, &[event, marker.clone()], cx);
        }
        for kind in ["runtime.compacted", "task.engine_changed", "checkpoint.restored", "runtime.context_edited", "turn.started"] {
            let barrier = JournalEvent { seq: mark.seq + 1, kind: kind.into(), ..marker.clone() };
            s.observe_compaction_measurements(&id, a.attempt, &[sample.clone(), barrier, marker.clone()], cx);
        }
        assert_eq!(s.compaction(&id), Some(&a));
        let later = JournalEvent { seq: mark.seq + 3, ts_ms: mark.at_ms + 200, ..sample.clone() };
        s.observe_compaction_measurements(&id, a.attempt, &[later.clone(), sample.clone(), marker.clone()], cx);
        s.observe_compaction_measurements(&id, a.attempt, &[later, marker], cx);
        assert_eq!(s.compaction_revision(&id), 1);
    });
    settle(cx);
    let result = report(&attempt(&s, cx, &id));
    assert_eq!(result.after.unwrap().seq, sample.seq);
    assert_eq!((result.later_turn_at, result.change), (None, ContextChange::Freed(500)));
    assert_eq!(counts(cx), (1, 0, 0));
    assert_eq!(mock(cx).calls_to("harness_journal").len(), reads);
    assert_eq!(witness(&s, cx, &id), before);
}

// AC-03.3 (échec) et AC-03.2 (le moteur ne sait pas résumer) : la raison est dite, rien ne change.
#[gpui_kit::test]
async fn ac_03_3_refus_du_moteur_raison_dite_rien_ne_change(cx: &mut TestAppContext) {
    let (s, id) = idle_at_90(cx, Some(MockCompaction { reply: CompactReply::Refused, after: AfterCompaction::Unmeasured })).await;
    let before = witness(&s, cx, &id);
    request(&s, cx, &id).expect("partie");
    settle(cx);
    let a = attempt(&s, cx, &id);
    let CompactPhase::Failed(reason) = &a.phase else { panic!("refus attendu : {:?}", a.phase) };
    assert!(reason.contains(COMPACT_REFUSED) && reason.contains("Nothing was retried"), "{reason}");
    assert!(mock(cx).compacted().is_empty());
    assert_eq!(counts(cx), (1, 0, 0));
    assert_eq!(witness(&s, cx, &id), before);
    assert_eq!(s.read_with(cx, |s, _| s.compaction_revision(&id)), 0);
    // Relu, une nouvelle décision est possible ; rien ne repart seul.
    assert_eq!(offer(&s, cx, &id), CompactOffer::Ready);
    s.update(cx, |s, cx| s.dismiss_compaction(&id, cx));
    assert!(s.read_with(cx, |s, _| s.compaction(&id).is_none()));
}

// SC-003 : trois essais (mesure, sans mesure, échec) ; les trois brouillons identiques avant et
// après ; le gain chiffré seulement pour des mesures comparables.
#[gpui_kit::test]
async fn sc_003_trois_essais_brouillons_identiques_gain_seulement_comparable(cx: &mut TestAppContext) {
    let trials = [
        MockCompaction::default(),
        MockCompaction { after: AfterCompaction::Unmeasured, ..MockCompaction::default() },
        MockCompaction { reply: CompactReply::Refused, after: AfterCompaction::Unmeasured },
        // Même moteur, autre fenêtre : réduite, mais rien de chiffré.
        MockCompaction { after: AfterCompaction::Measured { used: 400, size: 2_000 }, ..MockCompaction::default() },
    ];
    let mut gains = vec![];
    for trial in trials {
        let (s, id) = idle_at_90(cx, Some(trial)).await;
        let before = draft(cx, &id);
        request(&s, cx, &id).expect("partie");
        settle(cx);
        assert_eq!(draft(cx, &id), before);
        assert_eq!(draft(cx, &id).text, DRAFT);
        gains.push(match attempt(&s, cx, &id).phase {
            CompactPhase::Done(r) => Some(r.change),
            _ => None,
        });
    }
    assert_eq!(gains, [
        Some(ContextChange::Freed(500)),
        Some(ContextChange::Unknown),
        None,
        Some(ContextChange::NotComparable(crate::thread::context_usage::Mismatch::Window)),
    ]);
}

// AC-03.2 : pendant un tour, la raison apparaît, rien n'est envoyé ni interrompu ; au repos, l'action revient.
#[gpui_kit::test]
async fn ac_03_2_pendant_un_tour_raison_et_aucune_interruption(cx: &mut TestAppContext) {
    let (s, id) = idle_at_90(cx, Some(MockCompaction::default())).await;
    assert!(s.update(cx, |s, cx| s.queue_message(&id, message("Tour 2."), cx)));
    cx.run_until_parked();
    assert_eq!(s.read_with(cx, |s, _| s.tasks[&id].state), TaskState::Running);
    mock(cx).clear_calls();
    let CompactOffer::Unavailable(reason) = offer(&s, cx, &id) else { panic!("indisponible pendant un tour") };
    assert!(reason.contains("nothing is interrupted"), "{reason}");
    assert_eq!(request(&s, cx, &id), Err(reason));
    cx.run_until_parked();
    assert_eq!(counts(cx), (0, 0, 0));
    assert_eq!(s.read_with(cx, |s, _| s.tasks[&id].state), TaskState::Running);
    assert_eq!(draft(cx, &id).text, DRAFT);
    settle(cx);
    assert_eq!(offer(&s, cx, &id), CompactOffer::Ready);
}

// Recette (refus sur session active) : un tour part d'un autre client pendant la lecture de la
// référence. Revalidé ou refusé par l'hôte, rien n'est réduit, rien ne change.
#[gpui_kit::test]
async fn refus_sur_session_devenue_active_aucune_mutation(cx: &mut TestAppContext) {
    let (s, id) = idle_at_90(cx, Some(MockCompaction::default())).await;
    let draft_before = draft(cx, &id);
    request(&s, cx, &id).expect("partie");
    let other = mock(cx).real_call("harness_send", json!({"taskId": id, "consigne": "Autre client.", "attachments": []}));
    MockHarness::block_on(other).expect("tour d'un autre client");
    cx.run_until_parked();
    let a = attempt(&s, cx, &id);
    assert!(matches!(a.phase, CompactPhase::Failed(_)), "{:?}", a.phase);
    assert!(mock(cx).compacted().is_empty());
    assert!(counts(cx).0 <= 1);
    assert_eq!(draft(cx, &id), draft_before);
    let events: Vec<JournalEvent> = serde_json::from_value(
        MockHarness::block_on(mock(cx).real_call("harness_journal", json!({"taskId": id, "kinds": ["engine.claude.context_compacted"], "limit": 8}))).unwrap(),
    ).unwrap();
    assert!(events.is_empty(), "aucune réduction journalisée");
}

// Pendant la réduction : la file ne part pas, une seconde réduction est refusée ; à sa fin, le
// message attendu part une fois, après elle.
#[gpui_kit::test]
async fn exclusion_de_la_file_et_d_une_seconde_reduction(cx: &mut TestAppContext) {
    let (s, id) = idle_at_90(cx, Some(MockCompaction::default())).await;
    let release = held_answer(cx);
    request(&s, cx, &id).expect("partie");
    cx.run_until_parked();
    assert_eq!(attempt(&s, cx, &id).phase, CompactPhase::Sending);
    assert!(s.update(cx, |s, cx| s.queue_message(&id, message("B"), cx)));
    cx.run_until_parked();
    assert_eq!(counts(cx), (1, 0, 0), "B attend la fin de la réduction");
    assert!(request(&s, cx, &id).unwrap_err().contains("already in progress"));
    assert_eq!(counts(cx).0, 1);
    release.send(()).unwrap();
    settle(cx);
    assert!(matches!(attempt(&s, cx, &id).phase, CompactPhase::Done(_)));
    assert_eq!(counts(cx), (1, 0, 1));
    let order: Vec<String> = mock(cx).calls().into_iter().map(|(m, _)| m).filter(|m| m == "harness_compact" || m == "harness_send").collect();
    assert_eq!(order, ["harness_compact", "harness_send"]);
    assert_eq!(draft(cx, &id).text, DRAFT);
}

// Coupure pendant l'envoi : effet inconnu, rien n'est renvoyé ; au retour du lien, le journal
// prouve la réduction ; la réponse tardive de l'ancien lien est ignorée.
#[gpui_kit::test]
async fn coupure_puis_reprise_par_le_journal_sans_doublon(cx: &mut TestAppContext) {
    let (s, id) = idle_at_90(cx, Some(MockCompaction::default())).await;
    let release = held_answer(cx);
    request(&s, cx, &id).expect("partie");
    cx.run_until_parked();
    s.update(cx, |s, cx| s.disconnect(cx));
    let a = attempt(&s, cx, &id);
    assert!(matches!(a.phase, CompactPhase::Unverified { checked: false, .. }), "{:?}", a.phase);
    assert_eq!(offer(&s, cx, &id), CompactOffer::Busy);
    connect(&s, cx).await;
    settle(cx);
    let a = attempt(&s, cx, &id);
    let r = report(&a);
    assert_eq!((a.answer.clone(), r.change), (None, ContextChange::Freed(500)), "prouvée par le journal");
    let _ = release.send(());
    settle(cx);
    assert!(matches!(attempt(&s, cx, &id).phase, CompactPhase::Done(_)));
    assert_eq!(mock(cx).calls_to("harness_compact").len(), 1, "jamais renvoyée");
    assert_eq!(s.read_with(cx, |s, _| s.compaction_revision(&id)), 1);
    assert_eq!(draft(cx, &id).text, DRAFT);
}

// Réponse perdue : après effet, le journal la prouve ; sans effet, elle reste à vérifier, relue,
// et rien ne repart seul.
#[gpui_kit::test]
async fn reponse_perdue_relue_au_journal(cx: &mut TestAppContext) {
    let (s, id) = idle_at_90(cx, Some(MockCompaction { reply: CompactReply::Lost, ..MockCompaction::default() })).await;
    request(&s, cx, &id).expect("partie");
    settle(cx);
    let a = attempt(&s, cx, &id);
    assert!(matches!(a.answer, Some(CompactAnswer::Lost(_))));
    assert_eq!(report(&a).change, ContextChange::Freed(500));

    let (s, id) = idle_at_90(cx, Some(MockCompaction::default())).await;
    mock(cx).set_override("harness_compact", Some(Arc::new(|_, _| {
        Box::pin(async { Err("the harness did not respond to harness_compact".to_string()) })
    })));
    request(&s, cx, &id).expect("partie");
    settle(cx);
    let a = attempt(&s, cx, &id);
    assert!(matches!(a.phase, CompactPhase::Unverified { checked: true, .. }), "{:?}", a.phase);
    assert_eq!(counts(cx), (1, 0, 0));
    assert_eq!(offer(&s, cx, &id), CompactOffer::Ready, "journal relu : nouvelle décision possible");
    s.update(cx, |s, cx| s.recheck_compaction(&id, cx)).await;
    settle(cx);
    assert!(matches!(attempt(&s, cx, &id).phase, CompactPhase::Unverified { checked: true, .. }));
    assert_eq!(counts(cx), (1, 0, 0), "vérifier ne renvoie rien");
    assert_eq!(draft(cx, &id).text, DRAFT);
}

// Harness sans la capacité (Kernel ancien, Bash) : action absente, raison et nouvelle session
// proposée, en anglais puis en français ; aucun appel.
#[gpui_kit::test]
async fn sans_capacite_raison_en_anglais_et_en_francais(cx: &mut TestAppContext) {
    let (s, id) = idle_at_90(cx, None).await;
    let CompactOffer::Unavailable(en) = offer(&s, cx, &id) else { panic!("indisponible") };
    assert!(en.contains("doesn’t offer context reduction") && en.contains("start a new session"), "{en}");
    let fr = inser_core::i18n::with_language(inser_core::i18n::Language::French, || s.read_with(cx, |s, _| s.compaction_offer(&id)));
    let CompactOffer::Unavailable(fr) = fr else { panic!("indisponible") };
    assert!(fr.contains("ne propose pas de réduire le contexte") && fr.contains("nouvelle session"), "{fr}");
    assert!(request(&s, cx, &id).is_err());
    cx.run_until_parked();
    assert_eq!(counts(cx), (0, 0, 0));
    s.update(cx, |s, _| s.bash = true);
    let CompactOffer::Unavailable(bash) = offer(&s, cx, &id) else { panic!("indisponible") };
    assert!(bash.starts_with("Bash sessions can’t reduce"), "{bash}");
}

#[gpui_kit::test]
async fn compactage_runtime_erreur_apres_journal_et_changement_de_profil(cx: &mut TestAppContext) {
    let (s, id) = idle_at_90(cx, Some(MockCompaction::default())).await;
    request(&s, cx, &id).unwrap();
    settle(cx);
    s.update(cx, |s, cx| {
        let attempt = s.compaction.attempts.get_mut(&id).unwrap();
        let number = attempt.attempt;
        let event = JournalEvent {
            seq: attempt.reference_seq + 1,
            ts_ms: 1000,
            turn: None,
            task_id: id.clone(),
            kind: "runtime.compacted".into(),
            payload: Default::default(),
        };
        attempt.answer = Some(CompactAnswer::Refused("reset".into()));
        attempt.phase = CompactPhase::Reading;
        s.compaction_read(&id, number, s.rt.generation, Ok(vec![event]), cx);
        assert!(matches!(&s.compaction(&id).unwrap().phase, CompactPhase::Failed(reason) if reason.contains("reset")));
        assert_eq!(s.compaction_revision(&id), 2);
        s.rt.compact.profile = Some("autre-profil".into());
        s.select_compaction_profile();
        assert_eq!(s.compaction_revision(&id), 0);
        assert!(s.compaction(&id).is_none());
    });
    assert_eq!(counts(cx).0, 1);
}
