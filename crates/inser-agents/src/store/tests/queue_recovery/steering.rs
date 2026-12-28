//! US01 · Guider le tour en cours (T004). Un tour 7 de Codex travaille, B attend dans la file :
//! une consigne vise ce tour seul, texte seul. On compte chaque fois les appels de guidage,
//! d'arrêt et de nouvel envoi ; la file garde son ordre ; le texte ne quitte le brouillon que sur
//! un accusé `steered`, et seulement dans la version envoyée. Réponse perdue, fenêtre fermée,
//! changement de tour ou de profil : rien n'est renvoyé seul, un doublon est bloqué, et le journal
//! se consulte avant toute décision.

use super::*;
use crate::compose::drafts::Draft;
use crate::harness::mock::{MockSteering, SteerReply};
use crate::store::queue::RECEIPT_EVERY;
use futures::FutureExt as _;

const GUIDE: &str = "garde l’API publique";

fn steering(reply: SteerReply) -> Option<MockSteering> {
    Some(MockSteering { reply, ..MockSteering::default() })
}

/// Une session `engine` dont le tour `turn` travaille encore (les précédents finis).
async fn running_turn(cx: &mut TestAppContext, steer: Option<MockSteering>, engine: &str, turn: u32) -> (Entity<AgentsStore>, String) {
    let s = fresh_with(cx, MockOptions { seed: Some(7), steering: steer, ..MockOptions::instant() });
    connect(&s, cx).await;
    let task = NewTask {
        repo: Some("C:/Projets/inser".into()),
        engine: engine.into(),
        placement: Some(Placement::Worktree),
        mode: Some(PermissionMode::Auto),
        consigne: "Tour 1.".into(),
        ..Default::default()
    };
    let t = act(&s, cx, |s, cx| s.start_task(task, cx));
    cx.run_until_parked();
    let id = t.await.expect("démarrée");
    settle(&s, cx);
    for n in 2..turn {
        assert!(act(&s, cx, |s, cx| s.queue_message(&id, message(&format!("Tour {n}.")), cx)));
        settle(&s, cx);
    }
    start_turn(&s, cx, &id, turn);
    (s, id)
}

/// Le tour `turn` part et travaille (le harness simulé ne joue pas ses étapes).
fn start_turn(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str, turn: u32) {
    assert!(act(s, cx, |s, cx| s.queue_message(id, message(&format!("Tour {turn}.")), cx)));
    cx.run_until_parked();
    assert_eq!(read(s, cx, |s| s.visible_turn(id)), Some(turn), "le tour {turn} travaille");
}

fn set_draft(cx: &mut TestAppContext, id: &str, text: &str) {
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(id, Draft::text(text), cx)));
}

fn steer(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str, turn: u32, text: &str) -> Result<(), String> {
    let r = act(s, cx, |s, cx| s.steer_turn(id, turn, text, 0, cx));
    cx.run_until_parked();
    r
}

/// Appels de guidage, d'arrêt (Stop ou interruption) et de nouveau tour.
fn counts(cx: &mut TestAppContext) -> (usize, usize, usize) {
    let m = mock(cx);
    let stops = m.calls_to("harness_stop").len() + m.calls_to("harness_interrupt").len();
    let starts = m.calls_to("harness_send").len() + m.calls_to("harness_start").len() + m.calls_to("harness_resume").len();
    (m.calls_to("harness_steer").len(), stops, starts)
}

fn outcome(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Option<SteerOutcome> {
    read(s, cx, |s| s.steer_notice(id).map(|n| n.outcome))
}

fn intent(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Option<SteerIntent> {
    read(s, cx, |s| s.steering.intents.get(id).cloned())
}

fn stored_intent(cx: &mut TestAppContext, id: &str) -> Option<Value> {
    let key = format!("{id}#guidage");
    storage(cx).all(StoreName::Drafts).unwrap().into_iter().find(|(k, _)| *k == key).map(|(_, v)| v["guidage"].clone())
}

fn waiting_ids(s: &Entity<AgentsStore>, cx: &mut TestAppContext, id: &str) -> Vec<(String, QueueState, f64)> {
    queued(s, cx, id).into_iter().map(|m| (m.text, m.state, m.at)).collect()
}

mod queued_guidance;

// AC-01.1 et SC-001 (tour pilotable) : une seule consigne reçue par le tour 7, qui reste actif ;
// aucun arrêt ni départ ; B garde sa place puis part seul à la fin du tour, après rien d'autre.
#[gpui_kit::test]
async fn ac_01_1_le_tour_7_recoit_une_seule_consigne_et_b_garde_sa_place(cx: &mut TestAppContext) {
    let (s, id) = running_turn(cx, steering(SteerReply::Natural), "codex", 7).await;
    assert!(act(&s, cx, |s, cx| s.queue_message(&id, message("B"), cx)));
    let before = waiting_ids(&s, cx, &id);
    assert_eq!(before.iter().map(|(t, st, _)| (t.as_str(), *st)).collect::<Vec<_>>(), [("B", QueueState::Waiting)]);
    set_draft(cx, &id, GUIDE);
    assert_eq!(read(&s, cx, |s| s.steer_offer(&id)), SteerOffer::Ready { turn: 7 });
    mock(cx).clear_calls();

    steer(&s, cx, &id, 7, GUIDE).expect("partie");

    assert_eq!(counts(cx), (1, 0, 0), "une consigne, aucun arrêt, aucun départ");
    assert_eq!(mock(cx).calls_to("harness_steer"), [json!({"taskId": id, "expectedTurn": 7, "text": GUIDE})]);
    let got = mock(cx).steered();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].turn, got[0].text.as_str()), (7, GUIDE));
    assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Running);
    assert_eq!(read(&s, cx, |s| s.visible_turn(&id)), Some(7), "le tour 7 reste actif");
    assert_eq!(waiting_ids(&s, cx, &id), before, "B garde sa place et son rang");
    assert_eq!(outcome(&s, cx, &id), Some(SteerOutcome::Received));
    assert_eq!(draft(cx, &id), "", "la version envoyée quitte le brouillon");
    assert_eq!(intent(&s, cx, &id), None);
    assert_eq!(stored_intent(cx, &id), None, "résolue : plus rien de gardé");
    // Fin du tour : seul B part, une fois.
    mock(cx).clear_calls();
    settle(&s, cx);
    assert_eq!(sent_texts(cx), ["B"]);
    assert_eq!(mock(cx).steered().len(), 1, "aucune seconde injection");
}

// L'avis « reçue » ne parle que du tour guidé : il part à sa fin et ne revient pas aux suivants.
#[gpui_kit::test]
async fn l_avis_de_reception_part_avec_le_tour(cx: &mut TestAppContext) {
    let (s, id) = running_turn(cx, steering(SteerReply::Natural), "codex", 2).await;
    steer(&s, cx, &id, 2, GUIDE).expect("partie");
    assert_eq!(outcome(&s, cx, &id), Some(SteerOutcome::Received));
    cx.executor().advance_clock(RECEIPT_EVERY * 2);
    cx.run_until_parked();
    assert_eq!(outcome(&s, cx, &id), Some(SteerOutcome::Received), "rien ne dit encore qu'elle est lue");
    mock(cx).settle();
    cx.run_until_parked();
    assert_eq!(outcome(&s, cx, &id), None, "le tour 2 est fini");
    for turn in [3, 4] {
        start_turn(&s, cx, &id, turn);
        assert_eq!(outcome(&s, cx, &id), None, "tour {turn}");
        settle(&s, cx);
    }
    // Plus rien ne relit le journal.
    mock(cx).clear_calls();
    cx.executor().advance_clock(RECEIPT_EVERY * 3);
    cx.run_until_parked();
    assert!(mock(cx).calls_to("harness_journal").is_empty());
}

// « Occupé » et les refus ne parlent, eux aussi, que de leur tour ; le texte reste au brouillon. « Ce
// tour n'accepte plus de consigne » se lit après sa fin, jusqu'au départ du suivant.
#[gpui_kit::test]
async fn les_autres_avis_partent_aussi_avec_leur_tour(cx: &mut TestAppContext) {
    for (status, said) in [
        (SteerStatus::Busy, SteerOutcome::Busy),
        (SteerStatus::Rejected, SteerOutcome::Rejected),
        (SteerStatus::Unavailable, SteerOutcome::Unavailable),
    ] {
        let (s, id) = running_turn(cx, steering(SteerReply::Status(status)), "codex", 2).await;
        set_draft(cx, &id, GUIDE);
        steer(&s, cx, &id, 2, GUIDE).expect("partie");
        assert_eq!(outcome(&s, cx, &id), Some(said));
        mock(cx).settle();
        cx.run_until_parked();
        assert_eq!(outcome(&s, cx, &id), (said == SteerOutcome::Unavailable).then_some(said), "{status:?} après le tour 2");
        start_turn(&s, cx, &id, 3);
        assert_eq!(outcome(&s, cx, &id), None, "{status:?} pendant le tour 3");
        assert_eq!(draft(cx, &id), GUIDE);
    }
}

// Le harness ne pousse pas `turn.steer_confirmed` : le journal relu retire l'avis pendant le tour.
// Une seconde consigne a le sien, que la confirmation de la première ne retire pas.
#[gpui_kit::test]
async fn l_avis_de_reception_part_a_la_lecture(cx: &mut TestAppContext) {
    let (s, id) = running_turn(cx, steering(SteerReply::Natural), "claude", 2).await;
    steer(&s, cx, &id, 2, GUIDE).expect("partie");
    mock(cx).confirm_steer(&id);
    let wait = |cx: &mut TestAppContext| {
        cx.executor().advance_clock(RECEIPT_EVERY);
        cx.run_until_parked();
    };
    wait(cx);
    assert_eq!(outcome(&s, cx, &id), None, "lue");
    assert_eq!(read(&s, cx, |s| s.visible_turn(&id)), Some(2), "le tour continue");
    steer(&s, cx, &id, 2, "et les tests").expect("une autre");
    wait(cx);
    assert_eq!(outcome(&s, cx, &id), Some(SteerOutcome::Received), "celle-ci n'est pas encore lue");
    mock(cx).confirm_steer(&id);
    wait(cx);
    assert_eq!(outcome(&s, cx, &id), None);
}

// Un accusé ne supprime que la version envoyée : un brouillon retouché pendant l'appel reste.
#[gpui_kit::test]
async fn l_accuse_ne_retire_que_la_version_envoyee(cx: &mut TestAppContext) {
    let (s, id) = running_turn(cx, steering(SteerReply::Natural), "codex", 2).await;
    set_draft(cx, &id, GUIDE);
    act(&s, cx, |s, cx| s.steer_turn(&id, 2, GUIDE, 0, cx)).expect("partie");
    set_draft(cx, &id, "garde l’API publique et les tests");
    cx.run_until_parked();
    assert_eq!(outcome(&s, cx, &id), Some(SteerOutcome::Received));
    assert_eq!(draft(cx, &id), "garde l’API publique et les tests");
}

// Les six réponses : seul `steered` retire le texte ; `uncertain` garde la consigne à vérifier
// et bloque un doublon ; `unsupported` retire l'action ; `unavailable` relit le fil. Jamais
// d'arrêt, de départ, ni de changement de la file.
#[gpui_kit::test]
async fn les_six_reponses_de_l_hote(cx: &mut TestAppContext) {
    for status in [
        SteerStatus::Steered,
        SteerStatus::Busy,
        SteerStatus::Unsupported,
        SteerStatus::Unavailable,
        SteerStatus::Rejected,
        SteerStatus::Uncertain,
    ] {
        let (s, id) = running_turn(cx, steering(SteerReply::Status(status)), "codex", 2).await;
        assert!(act(&s, cx, |s, cx| s.queue_message(&id, message("B"), cx)));
        let before = waiting_ids(&s, cx, &id);
        set_draft(cx, &id, GUIDE);
        mock(cx).clear_calls();
        steer(&s, cx, &id, 2, GUIDE).expect("partie");
        let (steers, stops, starts) = counts(cx);
        assert_eq!((steers, stops, starts), (1, 0, 0), "{status:?}");
        assert_eq!(waiting_ids(&s, cx, &id), before, "{status:?} : la file ne bouge pas");
        assert_eq!(read(&s, cx, |s| s.tasks[&id].state), TaskState::Running, "{status:?}");
        let expected_draft = if status == SteerStatus::Steered { "" } else { GUIDE };
        assert_eq!(draft(cx, &id), expected_draft, "{status:?} : le texte");
        match status {
            SteerStatus::Uncertain => {
                assert_eq!(outcome(&s, cx, &id), None);
                let pending = intent(&s, cx, &id).expect("à vérifier");
                assert_eq!(pending.phase, SteerPhase::Unverified);
                assert_eq!(stored_intent(cx, &id).unwrap()["phase"], "unverified");
                assert_eq!(read(&s, cx, |s| s.steer_offer(&id)), SteerOffer::Pending);
                // Double clic : bloqué, sans appel.
                assert!(steer(&s, cx, &id, 2, GUIDE).is_err());
                assert!(steer(&s, cx, &id, 2, GUIDE).is_err());
                assert_eq!(counts(cx), (1, 0, 0));
            }
            other => {
                let expected = match other {
                    SteerStatus::Steered => SteerOutcome::Received,
                    SteerStatus::Busy => SteerOutcome::Busy,
                    SteerStatus::Unsupported => SteerOutcome::Unsupported,
                    SteerStatus::Unavailable => SteerOutcome::Unavailable,
                    _ => SteerOutcome::Rejected,
                };
                assert_eq!(outcome(&s, cx, &id), Some(expected));
                assert_eq!(intent(&s, cx, &id), None);
                assert_eq!(stored_intent(cx, &id), None, "{status:?} : résolue");
            }
        }
        if status == SteerStatus::Unsupported {
            assert!(matches!(read(&s, cx, |s| s.steer_offer(&id)), SteerOffer::Unavailable(_)), "l'action est retirée");
            assert!(steer(&s, cx, &id, 2, GUIDE).is_err());
            assert_eq!(counts(cx).0, 1);
        }
        if status == SteerStatus::Unavailable {
            assert!(!mock(cx).calls_to("harness_transcript").is_empty(), "le tour est relu");
        }
    }
}

// AC-01.2 : le tour 8 a remplacé le 7. Valider la commande préparée pour le 7 n'envoie rien,
// n'interrompt pas le 8, garde le texte et laisse la file disponible.
#[gpui_kit::test]
async fn ac_01_2_le_tour_8_a_remplace_le_7(cx: &mut TestAppContext) {
    let (s, id) = running_turn(cx, steering(SteerReply::Natural), "codex", 7).await;
    set_draft(cx, &id, GUIDE);
    mock(cx).settle();
    cx.run_until_parked();
    start_turn(&s, cx, &id, 8);
    mock(cx).clear_calls();
    let refusal = steer(&s, cx, &id, 7, GUIDE).unwrap_err();
    assert!(refusal.contains('8') && refusal.contains('7'), "{refusal}");
    assert_eq!(counts(cx), (0, 0, 0));
    assert_eq!(read(&s, cx, |s| s.visible_turn(&id)), Some(8), "le tour 8 continue");
    assert_eq!(draft(cx, &id), GUIDE);
    assert_eq!(outcome(&s, cx, &id), Some(SteerOutcome::Refused));
    assert_eq!(read(&s, cx, |s| s.steer_offer(&id)), SteerOffer::Ready { turn: 8 });
    // La file reste un choix : le texte y part derrière le tour 8.
    assert!(act(&s, cx, |s, cx| s.queue_message(&id, message(GUIDE), cx)));
    assert_eq!(queued(&s, cx, &id).len(), 1);
    assert_eq!(counts(cx), (0, 0, 0));
}

// AC-01.2 et SC-001 (tour non pilotable) : moteur absent de la liste, hôte sans guidage (Bash,
// ancien Kernel) ou lien perdu. L'indisponibilité est dite, rien ne part, rien ne s'arrête.
#[gpui_kit::test]
async fn ac_01_2_moteur_non_pilotable_ou_capacite_inconnue(cx: &mut TestAppContext) {
    let only_claude = Some(MockSteering { engines: vec!["claude".into()], reply: SteerReply::Natural });
    for steer_option in [only_claude, None] {
        let absent = steer_option.is_none();
        let (s, id) = running_turn(cx, steer_option, "codex", 3).await;
        set_draft(cx, &id, GUIDE);
        mock(cx).clear_calls();
        match read(&s, cx, |s| s.steer_offer(&id)) {
            SteerOffer::Unavailable(reason) if !absent => assert!(reason.contains("queue"), "{reason}"),
            SteerOffer::Absent if absent => {}
            other => panic!("{other:?}"),
        }
        let refusal = steer(&s, cx, &id, 3, GUIDE).unwrap_err();
        assert!(refusal.contains("queue"), "{refusal}");
        assert_eq!(counts(cx), (0, 0, 0));
        assert!(mock(cx).steered().is_empty(), "aucune injection");
        assert_eq!(draft(cx, &id), GUIDE);
        assert_eq!(read(&s, cx, |s| s.visible_turn(&id)), Some(3));
    }
    // Lien perdu : la capacité redevient inconnue jusqu'à la reconnexion.
    let (s, id) = running_turn(cx, steering(SteerReply::Natural), "codex", 2).await;
    assert_eq!(read(&s, cx, |s| s.steer_offer(&id)), SteerOffer::Ready { turn: 2 });
    mock(cx).lose_harness();
    cx.run_until_parked();
    assert_eq!(read(&s, cx, |s| s.steer_offer(&id)), SteerOffer::Absent);
    mock(cx).clear_calls();
    assert!(steer(&s, cx, &id, 2, GUIDE).is_err());
    assert_eq!(counts(cx).0, 0);
}

// AC-01.3 : la réponse se perd après réception. Le fil porte un texte identique, ce qui ne prouve
// rien : la consigne reste à vérifier. Rouverte, puis deux clics : doublon bloqué, rien n'est
// renvoyé. Le journal se consulte avant toute décision ; le texte reste au brouillon.
#[gpui_kit::test]
async fn ac_01_3_reponse_perdue_rouverte_double_clic_puis_journal(cx: &mut TestAppContext) {
    let (s, id) = running_turn(cx, steering(SteerReply::Lost), "codex", 7).await;
    assert!(act(&s, cx, |s, cx| s.queue_message(&id, message("B"), cx)));
    set_draft(cx, &id, GUIDE);
    mock(cx).clear_calls();
    steer(&s, cx, &id, 7, GUIDE).expect("partie");
    assert_eq!(mock(cx).steered().len(), 1, "reçue par le moteur");
    let shown = read(&s, cx, |s| crate::search::thread_text(s.logs.get(&id).map(|l| l.entries.as_slice())));
    assert!(shown.contains(GUIDE), "le fil porte le même texte");
    assert_eq!(intent(&s, cx, &id).unwrap().phase, SteerPhase::Unverified, "un texte identique ne prouve rien");
    assert_eq!(draft(cx, &id), GUIDE);

    // Le fil rouvert : la consigne est relue à vérifier, et rien ne part seul.
    let s = restart(&s, cx).await;
    mock(cx).clear_calls();
    settle(&s, cx);
    let pending = intent(&s, cx, &id).expect("relue");
    assert_eq!((pending.phase, pending.turn, pending.text.as_str()), (SteerPhase::Unverified, 7, GUIDE));
    assert_eq!(read(&s, cx, |s| s.steer_offer(&id)), SteerOffer::Pending);
    for _ in 0..2 {
        assert!(steer(&s, cx, &id, 7, GUIDE).is_err(), "doublon bloqué");
    }
    assert_eq!(mock(cx).calls_to("harness_steer").len(), 0);
    assert_eq!(mock(cx).steered().len(), 1, "une seule injection en tout");
    assert_eq!(draft(cx, &id), GUIDE);
    // Aucune décision avant le journal.
    assert!(act(&s, cx, |s, cx| s.resolve_steer(&id, false, cx)).is_err());
    let t = act(&s, cx, |s, cx| s.read_steer_journal(&id, cx));
    cx.run_until_parked();
    t.await;
    assert!(matches!(read(&s, cx, |s| s.steer_journal(&id).cloned()),
        Some(SteerJournal::Read(lines)) if lines.iter().any(|l| l.kind == "turn.steered" && l.turn == Some(7))));
    assert_eq!(intent(&s, cx, &id).unwrap().phase, SteerPhase::Unverified, "lire n'est pas trancher");
    // « Reçue » : seule la version envoyée quitte le brouillon, puis un nouveau guidage est possible.
    act(&s, cx, |s, cx| s.resolve_steer(&id, true, cx)).expect("décidé");
    assert_eq!(intent(&s, cx, &id), None);
    assert_eq!(stored_intent(cx, &id), None);
    assert_eq!(draft(cx, &id), "");
    assert_eq!(counts(cx).0, 0, "décider n'envoie rien");
}

// Coupure après admission : la fenêtre se ferme pendant l'appel (réponse jamais venue). Relue,
// la consigne est à vérifier ; « Abandonner » après le journal garde le texte.
#[gpui_kit::test]
async fn coupure_pendant_l_envoi_relue_a_verifier(cx: &mut TestAppContext) {
    let (s, id) = running_turn(cx, steering(SteerReply::Natural), "codex", 2).await;
    set_draft(cx, &id, GUIDE);
    let m = mock(cx);
    m.set_override(
        "harness_steer",
        Some(Arc::new(|params, mock| {
            // Reçue par le moteur, puis plus rien.
            let _ = MockHarness::block_on(mock.real_call("harness_steer", params));
            futures::future::pending().boxed()
        })),
    );
    steer(&s, cx, &id, 2, GUIDE).expect("partie");
    assert_eq!(intent(&s, cx, &id).unwrap().phase, SteerPhase::Sending);
    assert_eq!(stored_intent(cx, &id).unwrap()["phase"], "sending", "gardée avant l'appel");
    m.set_override("harness_steer", None);
    let s = restart(&s, cx).await;
    let pending = intent(&s, cx, &id).expect("relue");
    assert_eq!(pending.phase, SteerPhase::Unverified);
    assert!(pending.reason.is_some_and(|r| r.contains("window closed")));
    assert_eq!(stored_intent(cx, &id).unwrap()["phase"], "unverified");
    assert_eq!(m.steered().len(), 1);
    let t = act(&s, cx, |s, cx| s.read_steer_journal(&id, cx));
    cx.run_until_parked();
    t.await;
    act(&s, cx, |s, cx| s.resolve_steer(&id, false, cx)).expect("abandonnée");
    assert_eq!(draft(cx, &id), GUIDE, "abandonner garde le texte");
    assert_eq!(m.calls_to("harness_steer").len(), 1, "rien n'est renvoyé");
}

// Persistance refusée : rien ne part, le texte reste, aucune intention fantôme.
#[gpui_kit::test]
async fn persistance_refusee_rien_ne_part(cx: &mut TestAppContext) {
    let (s, id) = running_turn(cx, steering(SteerReply::Natural), "codex", 2).await;
    set_draft(cx, &id, GUIDE);
    storage(cx).set_failing_put(StoreName::Drafts, &format!("{id}#guidage"), Some("disque plein"));
    mock(cx).clear_calls();
    let refusal = steer(&s, cx, &id, 2, GUIDE).unwrap_err();
    assert!(refusal.contains("disque plein"), "{refusal}");
    assert_eq!(counts(cx), (0, 0, 0));
    assert_eq!(intent(&s, cx, &id), None);
    assert_eq!(draft(cx, &id), GUIDE);
    storage(cx).set_failing_put(StoreName::Drafts, "", None);
    steer(&s, cx, &id, 2, GUIDE).expect("le stockage revenu, elle part");
    assert_eq!(counts(cx).0, 1);
}

// 16 384 octets UTF-8 partent tels quels ; 16 385, une pièce jointe, un caractère nul ou une
// commande de gestion sont refusés sans appel, la file proposée.
#[gpui_kit::test]
async fn octets_utf8_pieces_et_commandes(cx: &mut TestAppContext) {
    let (s, id) = running_turn(cx, steering(SteerReply::Natural), "claude", 2).await;
    let limit = "é".repeat(STEER_TEXT_MAX / 2);
    mock(cx).clear_calls();
    for refused in [format!("{limit}a"), "a\0b".to_string(), "/goal finir".to_string(), " \n ".to_string()] {
        assert!(steer(&s, cx, &id, 2, &refused).is_err());
    }
    let with_file = act(&s, cx, |s, cx| s.steer_turn(&id, 2, GUIDE, 1, cx)).unwrap_err();
    assert!(with_file.contains("queue"), "{with_file}");
    assert_eq!(counts(cx), (0, 0, 0));
    steer(&s, cx, &id, 2, &limit).expect("16 384 octets");
    assert_eq!(mock(cx).calls_to("harness_steer")[0]["text"].as_str().map(str::len), Some(STEER_TEXT_MAX));
    assert_eq!(mock(cx).steered()[0].text, limit);
}

// Changement de profil : une consigne à vérifier venue d'un autre profil ne se vérifie pas avec
// ce journal-ci ; elle reste à vérifier et bloque tout doublon.
#[gpui_kit::test]
async fn changement_de_profil_garde_a_verifier(cx: &mut TestAppContext) {
    let (s, id) = running_turn(cx, steering(SteerReply::Lost), "codex", 2).await;
    steer(&s, cx, &id, 2, GUIDE).expect("partie");
    let key = format!("{id}#guidage");
    let mut raw = storage(cx).all(StoreName::Drafts).unwrap().into_iter().find(|(k, _)| *k == key).unwrap().1;
    raw["guidage"]["profile"] = json!("/autre/profil");
    storage(cx).put(StoreName::Drafts, &key, &raw).unwrap();
    let s = restart(&s, cx).await;
    mock(cx).clear_calls();
    let t = act(&s, cx, |s, cx| s.read_steer_journal(&id, cx));
    cx.run_until_parked();
    t.await;
    assert!(matches!(read(&s, cx, |s| s.steer_journal(&id).cloned()), Some(SteerJournal::Failed(r)) if r.contains("profile")));
    assert!(act(&s, cx, |s, cx| s.resolve_steer(&id, true, cx)).is_err());
    assert!(steer(&s, cx, &id, 2, GUIDE).is_err());
    assert_eq!(mock(cx).calls_to("harness_steer").len() + mock(cx).calls_to("harness_journal").len(), 0);
    assert_eq!(intent(&s, cx, &id).unwrap().phase, SteerPhase::Unverified);
}

#[gpui_kit::test]
async fn guidage_incertain_bloque_aussi_entree_et_invalide_le_journal_perdu(cx: &mut TestAppContext) {
    let (s, id) = running_turn(cx, steering(SteerReply::Lost), "codex", 2).await;
    set_draft(cx, &id, GUIDE);
    steer(&s, cx, &id, 2, GUIDE).unwrap();
    assert!(!act(&s, cx, |s, cx| s.queue_message(&id, message(GUIDE), cx)));
    assert!(act(&s, cx, |s, cx| s.queue_message(&id, message("B"), cx)));
    let t = act(&s, cx, |s, cx| s.read_steer_journal(&id, cx));
    cx.run_until_parked();
    t.await;
    assert!(matches!(read(&s, cx, |s| s.steer_journal(&id).cloned()), Some(SteerJournal::Read(_))));
    mock(cx).lose_harness();
    cx.run_until_parked();
    assert!(read(&s, cx, |s| s.steer_journal(&id).is_none()));
    assert!(act(&s, cx, |s, cx| s.resolve_steer(&id, true, cx)).is_err());
    assert_eq!(draft(cx, &id), GUIDE);
}

#[gpui_kit::test]
async fn guidage_malforme_jamais_ecrase_au_redemarrage(cx: &mut TestAppContext) {
    let (s, id) = running_turn(cx, steering(SteerReply::Natural), "codex", 2).await;
    let key = format!("{id}#guidage");
    let kept = json!({"text":"","files":[], "guidage":{"text":"à préserver"}});
    storage(cx).put(StoreName::Drafts, &key, &kept).unwrap();
    let s = restart(&s, cx).await;
    mock(cx).clear_calls();
    assert!(steer(&s, cx, &id, 2, GUIDE).unwrap_err().contains("local storage"));
    assert_eq!(counts(cx).0, 0);
    assert!(storage(cx).read(StoreName::Drafts).unwrap().entries.contains(&(key, kept)));
}

#[gpui_kit::test]
async fn guidage_le_choix_interrompre_conserve_la_cible(cx: &mut TestAppContext) {
    let (s, id) = running_turn(cx, steering(SteerReply::Natural), "codex", 2).await;
    assert!(act(&s, cx, |s, cx| s.queue_message(&id, message("B"), cx)));
    let before = waiting_ids(&s, cx, &id);
    mock(cx).clear_calls();
    assert!(!act(&s, cx, |s, cx| s.queue_and_interrupt(&id, message("C"), 1, cx)));
    assert_eq!(counts(cx), (0, 0, 0));
    assert_eq!(waiting_ids(&s, cx, &id), before);
    assert!(act(&s, cx, |s, cx| s.queue_and_interrupt(&id, message("C"), 2, cx)));
    cx.run_until_parked();
    assert_eq!(counts(cx).0, 0);
    assert_eq!(counts(cx).1, 1);
    settle(&s, cx);
    assert_eq!(sent_texts(cx).first().map(String::as_str), Some("C"));
}

#[gpui_kit::test]
async fn guidage_recuperation_conserve_les_deux_textes(cx: &mut TestAppContext) {
    let (s, id) = running_turn(cx, steering(SteerReply::Lost), "codex", 2).await;
    set_draft(cx, &id, GUIDE);
    steer(&s, cx, &id, 2, GUIDE).unwrap();
    set_draft(cx, &id, "Un autre texte");
    let t = act(&s, cx, |s, cx| s.read_steer_journal(&id, cx));
    cx.run_until_parked();
    t.await;
    act(&s, cx, |s, cx| s.resolve_steer(&id, false, cx)).unwrap();
    assert_eq!(draft(cx, &id), format!("Un autre texte\n\n{GUIDE}"));
    assert!(intent(&s, cx, &id).is_none());
}
