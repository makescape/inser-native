//! Port de `harness/mock.test.ts`.

use serde_json::json;

use super::*;
use crate::harness::mock::usage::usage_fixture;
use crate::harness::mock::{parse_unknown_methods, redact_command, redact_url};

const USER_STOP: &str = "tour arrêté avant sa fin : arrêté par l’utilisateur";
const ID: &str = "desk-1795942800000-abc123";

#[test]
fn horloge_de_l_app_date_les_sessions_et_ne_cumule_pas_les_minuteries() {
    use std::sync::atomic::{AtomicI64, Ordering::SeqCst};

    use crate::derive::{ago, last_activity};
    use crate::harness::mock::EPOCH;
    use crate::thread::rows::format_working_timer;

    const NOW: i64 = EPOCH + 90 * 86_400_000;
    static CLOCK: AtomicI64 = AtomicI64::new(NOW);
    // Horloge contrôlée et minuteries manuelles pour reproduire une machine ouverte plusieurs heures.
    let options = MockOptions { instant: true, live: false, ..Default::default() };
    let mock = MockHarness::with_clock(options.clone(), Some(|| CLOCK.load(SeqCst)));
    let client = HarnessClient::new(mock.clone());
    let fixture = Fixture { mock, client, updates: Arc::default(), lost: Arc::default() };
    let seeded = fixture.subscribe().tasks;
    let deterministic = MockHarness::new(options);
    assert_eq!(seeded, deterministic.snapshot().tasks, "les identifiants de démonstration restent stables");
    let fixed = HarnessClient::new(deterministic);
    let first = b(fixed.transcript(TaskCall::new(&seeded[0].task_id))).unwrap();
    assert_eq!(first[0].ts_ms, EPOCH - 3 * 3_600_000, "les scénarios conservent leur époque de référence");
    let mut ages = std::collections::HashSet::new();
    for session in seeded {
        let rows = b(fixture.client.transcript(TaskCall::new(&session.task_id))).unwrap();
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|e| (NOW - 3 * 3_600_000..=NOW).contains(&e.ts_ms)), "{}", session.task_id);
        let age = ago(last_activity(&session.task_id, Some(&rows)), NOW);
        if session.task_id == "desk-1795941000000-9a2c44" {
            assert_eq!(age, "now");
            let user = rows.iter().find(|e| e.role == Role::User).unwrap();
            assert_eq!(format_working_timer(user.ts_ms, NOW), "3s");
        }
        ages.insert(age);
    }
    assert!(ages.len() > 2, "les anciennes sessions ne doivent pas toutes afficher la même ancienneté");

    let later = NOW + 2 * 3_600_000;
    CLOCK.store(later, SeqCst);
    fixture.start("auto", ID).unwrap();
    fixture.start("auto", "desk-1795942800000-def234").unwrap();
    fixture.settle();
    let rows = || b(fixture.client.transcript(TaskCall::new(ID))).unwrap();
    assert!(rows().iter().any(|e| e.role == Role::User));
    assert!(rows().iter().all(|e| e.ts_ms == later), "aucune avancée artificielle lors de tours parallèles");
    assert_eq!(format_working_timer(rows()[0].ts_ms, later), "0s");
    CLOCK.store(later + 39_000, SeqCst);
    fixture.send(ID, "Une seconde consigne.").unwrap();
    fixture.settle();
    assert_eq!(rows().iter().filter(|e| e.role == Role::User).map(|e| e.ts_ms).collect::<Vec<_>>(), [later, later + 39_000]);
}

fn has_tool_use(f: &Fixture) -> bool {
    f.blocks().iter().any(|b| kind(b) == "tool_use")
}

#[test]
fn approbation_apercu_sur_demande_et_motif_uniquement_pour_un_refus() {
    let f = fresh(7);
    f.start_with(json!({"consigne":"/diff","permissionMode":"auto"})).unwrap();
    f.settle();
    let card = f.mock.snapshot().cards.remove(0);
    assert_eq!(card.name, "fs.write");
    let Some(CardWriteDiff::Text { diff, truncated: false }) = b(f.client.card_write_diff(&card.id)).unwrap() else { panic!("diff attendu") };
    assert!(diff.contains("\n-") && diff.contains("\n+"));
    assert!(f.mock.calls_to("harness_answer").is_empty());
    for (decision, note) in [("allow", json!("motif")), ("deny", json!(false)), ("deny", json!("  ")), ("deny", json!("é".repeat(2001)))] {
        assert!(f.call("harness_answer", json!({"decision":decision,"scope":"once","cardId":card.id,"note":note})).is_err());
        assert_eq!(f.mock.snapshot().cards.as_slice(), std::slice::from_ref(&card));
    }
    b(f.client.deny_with_note(&card.id, "é".repeat(2000))).unwrap();
    f.settle();
    assert!(f.mock.snapshot().cards.is_empty());
    assert!(b(f.client.card_write_diff(&card.id)).is_err());
    assert!(f.mock.calls_to("harness_answer").iter().all(|p| p.get("note").is_none()));
}

#[test]
fn approbation_apercus_partiels_ou_impossibles_ne_tranchent_rien() {
    for variant in ["binaire", "volumineux", "tronqué", "erreur"] {
        let f = fresh(7);
        f.start_with(json!({"consigne":format!("/diff {variant}"),"permissionMode":"auto"})).unwrap();
        f.settle();
        let card = &f.mock.snapshot().cards[0];
        let result = b(f.client.card_write_diff(&card.id));
        match variant {
            "binaire" => assert_eq!(result.unwrap(), Some(CardWriteDiff::Binary)),
            "volumineux" => assert_eq!(result.unwrap(), Some(CardWriteDiff::Unavailable { truncated: true })),
            "tronqué" => assert!(matches!(result, Ok(Some(CardWriteDiff::Text { truncated: true, .. })))),
            _ => assert!(result.unwrap_err().contains("Could not read the proposed change")),
        }
        assert_eq!(f.mock.snapshot().cards.as_slice(), std::slice::from_ref(card));
        assert!(f.mock.calls_to("harness_answer").is_empty());
    }
}

#[test]
fn question_les_reponses_invalides_laissent_la_demande_ouverte() {
    let f = fresh(7);
    f.start_with(json!({"consigne":"/question", "permissionMode":"full"})).unwrap();
    f.settle();
    let snapshot = f.mock.snapshot();
    assert_eq!(snapshot.tasks[0].state, TaskState::Running);
    assert!(snapshot.cards.is_empty());
    assert_eq!(snapshot.questions.len(), 1);
    let question = &snapshot.questions[0];
    assert!(f.updates().contains(&Update::Question { question: question.clone() }));
    for answers in [
        json!({"inconnue":["x"]}), json!({"scope":[]}), json!({"scope":["a","b"]}),
        json!({"checks":["a","b","c","d","e"]}), json!({"scope":["é".repeat(2001)]}), json!({"checks":[1]}),
    ] {
        assert!(f.call("harness_answer_question", json!({"questionId":question.id,"answers":answers})).is_err());
        assert_eq!(f.mock.snapshot().questions, snapshot.questions);
    }

    // Une réponse partielle est valide. La limite du texte libre se compte en caractères.
    let call = AnswerQuestion {
        question_id: question.id.clone(),
        answers: QuestionAnswers::from([("checks".into(), vec!["Intégration".into(), "é".repeat(2000)])]),
        ..Default::default()
    };
    b(f.client.answer_question(call.clone())).unwrap();
    f.settle();
    assert!(f.mock.snapshot().questions.is_empty());
    assert_eq!(f.states().last(), Some(&TaskState::Idle));
    assert!(b(f.client.answer_question(call)).is_err());
    assert_eq!(f.updates().iter().filter(|u| matches!(u, Update::QuestionClosed { .. })).count(), 1);
}

#[test]
fn question_passer_ou_arreter_clot_la_demande_une_seule_fois() {
    for method in ["harness_answer_question", "harness_interrupt", "harness_stop", "harness_close", "harness_delete"] {
        let f = fresh(7);
        f.start_with(json!({"consigne":"/question"})).unwrap();
        f.settle();
        let question_id = f.mock.snapshot().questions[0].id.clone();
        if method == "harness_answer_question" {
            b(f.client.answer_question(AnswerQuestion { question_id: question_id.clone(), ..Default::default() })).unwrap();
            assert_eq!(f.mock.calls_to(method), [json!({"questionId":question_id})]);
        } else {
            f.call(method, json!({"taskId":ID})).unwrap();
        }
        f.settle();
        assert!(f.mock.snapshot().questions.is_empty(), "{method}");
        let closed = Update::QuestionClosed { task_id: ID.into(), question_id };
        assert_eq!(f.updates().iter().filter(|u| **u == closed).count(), 1, "{method}");
    }
}

// « un tour complet en Auto : starting → running → deltas, entrées, idle, changements »
#[test]
fn un_tour_complet_en_auto() {
    let f = fresh(7);
    let view = f.start("auto", ID).unwrap();
    assert_eq!(view.state, TaskState::Starting);
    f.settle();
    assert_eq!(f.states(), vec![TaskState::Starting, TaskState::Running, TaskState::Idle]);
    let updates = f.updates();
    assert!(updates.iter().any(|u| matches!(u, Update::Delta { kind: DeltaKind::Reasoning, .. })));
    assert!(updates.iter().any(|u| matches!(u, Update::Delta { kind: DeltaKind::Text, .. })));
    assert!(f.cards().is_empty());
    let bs = f.blocks();
    assert_eq!(
        bs.iter().map(kind).collect::<Vec<_>>(),
        ["text", "reasoning", "tool_use", "tool_result", "text", "tool_use", "tool_result", "text"]
    );
    assert!(bs.iter().filter_map(result_status).all(|(s, _)| s == "ok"));
    // Les deltas d'un texte reconstituent l'entrée qui les remplace.
    let reasoning = bs.iter().find_map(|b| if let Block::Reasoning { text } = b { Some(text.clone()) } else { None }).unwrap();
    let streamed: String = updates
        .iter()
        .filter_map(|u| if let Update::Delta { kind: DeltaKind::Reasoning, text, .. } = u { Some(text.clone()) } else { None })
        .collect();
    assert_eq!(reasoning, streamed);
    let changes = b(f.client.changes(TaskCall::new(ID))).unwrap();
    assert_eq!(changes.files.len(), 1);
    assert!(changes.checkpoint.is_some());
    let entries: Vec<Entry> = updates.iter().flat_map(|u| if let Update::Entries { entries, .. } = u { entries.clone() } else { vec![] }).collect();
    assert_eq!(b(f.client.transcript(TaskCall::new(ID))).unwrap(), entries);
}

// « en Ask, une carte arrête le tour ; allow la ferme et le tour finit »
#[test]
fn en_ask_une_carte_arrete_le_tour() {
    let f = fresh(7);
    f.start("ask", ID).unwrap();
    f.settle();
    let cards = f.cards();
    assert_eq!(cards.len(), 1);
    assert_eq!((cards[0].task_id.as_str(), cards[0].kind, cards[0].name.as_str(), cards[0].groupable, cards[0].turn), (ID, RequestKind::Tool, "run_code", true, 1));
    assert_eq!(f.mock.snapshot().cards.iter().map(|c| c.id.clone()).collect::<Vec<_>>(), vec![cards[0].id.clone()]);
    assert_eq!(f.mock.snapshot().tasks[0].state, TaskState::Running);
    b(f.client.answer(AnswerCall { root_id: None, card_id: cards[0].id.clone(), decision: AnswerDecision::Allow, scope: Scope::Turn })).unwrap();
    f.settle();
    assert!(f.updates().iter().any(|u| matches!(u, Update::CardClosed { card_id, .. } if *card_id == cards[0].id)));
    // Portée `turn` : la seconde cellule passe sans carte.
    assert_eq!(f.cards().len(), 1);
    assert_eq!(f.states().last(), Some(&TaskState::Idle));
    assert!(f.mock.snapshot().cards.is_empty());
    assert!(b(f.client.answer(AnswerCall { root_id: None, card_id: cards[0].id.clone(), decision: AnswerDecision::Allow, scope: Scope::Once })).is_err());
}

// « en Ask, deny donne un tool_result refusé et le tour conclut sans écrire »
#[test]
fn en_ask_deny_donne_un_tool_result_refuse() {
    let f = fresh(7);
    f.start("ask", ID).unwrap();
    f.settle();
    let card = f.cards()[0].clone();
    b(f.client.answer(AnswerCall { root_id: None, card_id: card.id, decision: AnswerDecision::Deny, scope: Scope::Once })).unwrap();
    f.settle();
    let results: Vec<_> = f.blocks().iter().filter_map(|b| result_status(b).map(|(s, e)| (s.to_string(), e.map(str::to_string)))).collect();
    assert_eq!(results.last().unwrap(), &("denied".to_string(), Some("the user refused this request".to_string())));
    assert_eq!(f.states().last(), Some(&TaskState::Idle));
    assert!(b(f.client.changes(TaskCall::new(ID))).unwrap().files.is_empty());
}

// « en Plan, aucune carte et aucun changement »
#[test]
fn en_plan_aucune_carte_et_aucun_changement() {
    let f = fresh(7);
    f.start("plan", ID).unwrap();
    f.settle();
    assert!(f.cards().is_empty());
    assert!(b(f.client.changes(TaskCall::new(ID))).unwrap().files.is_empty());
    assert_eq!(f.blocks().iter().filter(|b| kind(b) == "tool_use").count(), 1);
}

// « interrompre une carte en attente : cardClosed, refus, le tour continue et conclut »
#[test]
fn interrompre_une_carte_en_attente() {
    let f = fresh(7);
    f.start("ask", ID).unwrap();
    f.settle();
    assert!(b(f.client.interrupt(TaskCall::new(ID))).unwrap());
    f.settle();
    let card = f.cards()[0].clone();
    assert!(f.updates().iter().any(|u| matches!(u, Update::CardClosed { card_id, .. } if *card_id == card.id)));
    let bs = f.blocks();
    assert_eq!(result_status(&bs[bs.len() - 2]), Some(("denied", Some("the user interrupted the task"))));
    // Le tour n'est pas arrêté : l'agent conclut, sans notice de fin de tour.
    assert_eq!(kind(bs.last().unwrap()), "text");
    assert!(!bs.iter().any(|b| kind(b) == "notice"));
    assert_eq!(f.states().last(), Some(&TaskState::Idle));
    assert!(f.mock.snapshot().cards.is_empty());
    assert_eq!(f.mock.snapshot().tasks[0].error, None);
    assert!(!b(f.client.interrupt(TaskCall::new(ID))).unwrap());
}

// « interrompre une cellule qui tourne : résultat interrupted au modèle, le tour continue »
#[test]
fn interrompre_une_cellule_qui_tourne() {
    let f = fresh(7);
    f.start("auto", ID).unwrap();
    f.step_until(has_tool_use);
    assert!(b(f.client.interrupt(TaskCall::new(ID))).unwrap());
    f.settle();
    let bs = f.blocks();
    let results: Vec<_> = bs.iter().filter_map(result_status).collect();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].0, "interrupted");
    assert_eq!(kind(bs.last().unwrap()), "text");
    assert_eq!(f.states().last(), Some(&TaskState::Idle));
    // Pendant le raisonnement, rien à interrompre : `false`, et le tour suit son cours.
    f.send(ID, "Reprends.").unwrap();
    assert!(!b(f.client.interrupt(TaskCall::new(ID))).unwrap());
    f.settle();
    assert_eq!(f.blocks().iter().filter_map(result_status).filter(|(s, _)| *s == "ok").count(), 2);
}

// « Stop sur une carte en attente : refus, turn.failed de l'utilisateur, la session reste ouverte »
#[test]
fn stop_sur_une_carte_en_attente() {
    let f = fresh(7);
    f.start("ask", ID).unwrap();
    f.settle();
    assert!(b(f.client.stop(TaskCall::new(ID))).unwrap());
    f.settle();
    let card = f.cards()[0].clone();
    assert!(f.updates().iter().any(|u| matches!(u, Update::CardClosed { card_id, .. } if *card_id == card.id)));
    let bs = f.blocks();
    assert_eq!(result_status(&bs[bs.len() - 2]), Some(("denied", Some("the user interrupted the task"))));
    assert_eq!(bs.last().unwrap(), &Block::Notice { kind: "turn.failed".into(), text: USER_STOP.into() });
    assert_eq!(f.updates().last().unwrap(), &Update::Status { task_id: ID.into(), state: TaskState::Idle, error: Some(USER_STOP.into()) });
    assert!(f.mock.snapshot().cards.is_empty());
    // Sans tour admis : l'interruption seule, rien à arrêter.
    assert!(!b(f.client.stop(TaskCall::new(ID))).unwrap());
}

// « Stop en pleine cellule : résultat gardé au journal, rien au modèle ; send repart et efface l'erreur »
#[test]
fn stop_en_pleine_cellule() {
    let f = fresh(7);
    f.start("auto", ID).unwrap();
    f.step_until(has_tool_use);
    assert!(b(f.client.stop(TaskCall::new(ID))).unwrap());
    let after = f.updates().len();
    f.settle();
    // Plus rien après l'arrêt : ni réponse du modèle, ni minuterie.
    assert_eq!(f.updates().len(), after);
    let bs = f.blocks();
    assert_eq!(result_status(&bs[bs.len() - 2]).map(|r| r.0), Some("interrupted"));
    assert_eq!(bs.last().unwrap(), &Block::Notice { kind: "turn.failed".into(), text: USER_STOP.into() });
    assert_eq!(f.states().last(), Some(&TaskState::Idle));
    f.send(ID, "Reprends, s'il te plaît.").unwrap();
    f.settle();
    let statuses: Vec<Update> = f.updates().into_iter().filter(|u| matches!(u, Update::Status { .. })).collect();
    assert_eq!(
        statuses[statuses.len() - 2..],
        [
            Update::Status { task_id: ID.into(), state: TaskState::Running, error: None },
            Update::Status { task_id: ID.into(), state: TaskState::Idle, error: None }
        ]
    );
    assert_eq!(b(f.client.transcript(TaskCall::new(ID))).unwrap().last().unwrap().turn, Some(2));
}

// « Stop pendant le démarrage : le tour finit sans avoir commencé »
#[test]
fn stop_pendant_le_demarrage() {
    let f = fresh(7);
    f.start("auto", ID).unwrap();
    assert!(b(f.client.stop(TaskCall::new(ID))).unwrap());
    f.settle();
    assert_eq!(f.blocks(), vec![Block::Notice { kind: "turn.failed".into(), text: USER_STOP.into() }]);
    assert_eq!(f.states(), vec![TaskState::Starting, TaskState::Idle]);
    assert!(err(f.client.stop(TaskCall::new("desk-1795942800000-nope00"))).contains("inconnue dans cette fenêtre"));
}

const DELEGATE: &str = "Lance des sous-agents pour relire le diff.";

// « une consigne qui demande des sous-agents : un sous-agent seul, puis un lot de trois dont un échoue »
#[test]
fn une_consigne_qui_demande_des_sous_agents() {
    let f = fresh(7);
    f.start_with(json!({ "consigne": DELEGATE })).unwrap();
    f.settle();
    let bs = f.blocks();
    let calls: Vec<(String, String, serde_json::Value)> = bs
        .iter()
        .filter_map(|b| if let Block::ToolUse { id, name, input, .. } = b { Some((id.clone(), name.clone(), input.clone())) } else { None })
        .collect();
    assert_eq!(calls.iter().map(|c| c.1.as_str()).collect::<Vec<_>>(), ["delegate", "delegate"]);
    let agents = calls[1].2["agents"].as_array().unwrap();
    assert_eq!((agents[0]["engine"].as_str(), agents[0]["title"].as_str()), (Some("claude"), Some("Test coverage")));
    assert_eq!((agents[1]["agent"].as_str(), agents[1]["title"].as_str()), (Some("reviewer"), Some("Security review")));
    assert_eq!((agents[2]["engine"].as_str(), agents[2]["title"].as_str()), (Some("claude"), Some("Dependency audit")));
    let agent_blocks: Vec<(String, String, Option<bool>)> = bs
        .iter()
        .filter_map(|b| if let Block::Agent { agent_id, step, ok, .. } = b { Some((agent_id.clone(), step.clone(), *ok)) } else { None })
        .collect();
    let started: Vec<String> = agent_blocks.iter().filter(|a| a.1 == "started").map(|a| a.0.clone()).collect();
    assert_eq!(started, vec![format!("{}-1", calls[0].0), format!("{}-1", calls[1].0), format!("{}-2", calls[1].0), format!("{}-3", calls[1].0)]);
    let finished: Vec<Option<bool>> = agent_blocks.iter().filter(|a| a.1 == "finished").map(|a| a.2).collect();
    assert_eq!(finished, vec![Some(true), Some(true), Some(true), Some(false)]);
    let results: Vec<(String, String)> = bs
        .iter()
        .filter_map(|b| if let Block::ToolResult { status, output, .. } = b { Some((status.clone(), output.clone().unwrap_or_default())) } else { None })
        .collect();
    assert_eq!(results.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), ["ok", "ok"]);
    assert!(results[1].1.contains("=== claude · Dependency audit (FAILED) ==="));
    assert_eq!(f.states().last(), Some(&TaskState::Idle));
    assert!(b(f.client.transcript(TaskCall::new(ID))).unwrap().len() > agent_blocks.len());
}

// « Stop pendant les sous-agents : l'appel interrompu, des sous-agents sans fin »
#[test]
fn stop_pendant_les_sous_agents() {
    let f = fresh(7);
    f.start_with(json!({ "consigne": DELEGATE })).unwrap();
    f.step_until(|f| f.blocks().iter().any(|b| matches!(b, Block::Agent { step, .. } if step == "started")));
    assert!(b(f.client.stop(TaskCall::new(ID))).unwrap());
    f.settle();
    let bs = f.blocks();
    assert_eq!(result_status(&bs[bs.len() - 2]).map(|r| r.0), Some("interrupted"));
    assert_eq!(bs.last().unwrap(), &Block::Notice { kind: "turn.failed".into(), text: USER_STOP.into() });
    assert!(!bs.iter().any(|b| matches!(b, Block::Agent { step, .. } if step == "finished")));
}

// « les seq des entrées croissent strictement, toutes tâches confondues »
#[test]
fn les_seq_des_entrees_croissent_strictement() {
    let f = fresh(7);
    f.start("auto", "desk-1795942800000-aaaaaa").unwrap();
    f.start("ask", "desk-1795942800000-bbbbbb").unwrap();
    f.settle();
    let seqs: Vec<i64> = f.updates().iter().filter_map(|u| if let Update::Entries { seq, .. } = u { Some(*seq) } else { None }).collect();
    assert!(seqs.len() > 5);
    assert!(seqs.windows(2).all(|w| w[1] > w[0]));
    for u in f.updates() {
        if let Update::Entries { seq, entries, .. } = u {
            assert!(entries.iter().all(|e| e.seq == seq));
        }
    }
}

// « snapshot + updates = état courant (démo, tâche en cours reprise) »
#[test]
fn snapshot_et_updates_egalent_l_etat_courant() {
    let f = Fixture::new(MockOptions { instant: true, seed: Some(3), ..MockOptions::default() });
    let snapshot = f.subscribe();
    assert_eq!(snapshot.tasks.len(), 6);
    let states: std::collections::HashSet<TaskState> = snapshot.tasks.iter().map(|t| t.state).collect();
    assert_eq!(states, [TaskState::Idle, TaskState::Failed, TaskState::Closed, TaskState::Running].into_iter().collect());
    assert_eq!(snapshot.cards.len(), 1);
    let mut transcripts: indexmap::IndexMap<String, Vec<Entry>> =
        snapshot.tasks.iter().map(|t| (t.task_id.clone(), b(f.client.transcript(TaskCall::new(&t.task_id))).unwrap())).collect();
    f.settle();
    // Rejoue les updates sur le snapshot, comme le ferait le store.
    let mut tasks: indexmap::IndexMap<String, TaskView> = snapshot.tasks.iter().map(|t| (t.task_id.clone(), t.clone())).collect();
    let mut cards: indexmap::IndexMap<String, Card> = snapshot.cards.iter().map(|c| (c.id.clone(), c.clone())).collect();
    for u in f.updates() {
        match u {
            Update::Status { task_id, state, error } => {
                let t = tasks.get_mut(&task_id).unwrap();
                t.state = state;
                t.error = error;
            }
            Update::Card { card } => {
                cards.insert(card.id.clone(), card);
            }
            Update::CardClosed { card_id, .. } => {
                cards.shift_remove(&card_id);
            }
            Update::Entries { task_id, seq, entries } => {
                let list = transcripts.get_mut(&task_id).unwrap();
                if !list.iter().any(|e| e.seq == seq) {
                    list.extend(entries);
                }
            }
            _ => {}
        }
    }
    let now = f.mock.snapshot();
    assert_eq!(tasks.values().cloned().collect::<Vec<_>>(), now.tasks);
    assert_eq!(cards.values().cloned().collect::<Vec<_>>(), now.cards);
    for t in &now.tasks {
        assert_eq!(transcripts[&t.task_id], b(f.client.transcript(TaskCall::new(&t.task_id))).unwrap());
    }
    // La tâche en cours a fini son tour ; celle en attente de carte attend toujours.
    assert_eq!(now.tasks.iter().filter(|t| t.state == TaskState::Running).count(), 1);
}

// « même graine, mêmes données »
#[test]
fn meme_graine_memes_donnees() {
    let a = Fixture::new(MockOptions { instant: true, seed: Some(11), live: false, ..MockOptions::default() });
    let z = Fixture::new(MockOptions { instant: true, seed: Some(11), live: false, ..MockOptions::default() });
    let id = a.mock.snapshot().tasks[0].task_id.clone();
    assert_eq!(b(a.client.transcript(TaskCall::new(&id))).unwrap(), b(z.client.transcript(TaskCall::new(&id))).unwrap());
    assert_eq!(b(a.client.changes(TaskCall::new(&id))).unwrap(), b(z.client.changes(TaskCall::new(&id))).unwrap());
}

// « erreurs du contrat : tâche inconnue, id invalide, fermée, reprise »
#[test]
fn erreurs_du_contrat() {
    let f = fresh(7);
    assert!(err(f.client.transcript(TaskCall::new("desk-inconnue"))).contains("inconnue"));
    assert!(f.start("auto", "tache-1").unwrap_err().contains("invalide"));
    f.start("auto", ID).unwrap();
    f.settle();
    b(f.client.close(TaskCall::new(ID))).unwrap();
    assert_eq!(f.states().last(), Some(&TaskState::Closed));
    assert!(f.send(ID, "Corrige le filtre des sessions fermées.").unwrap_err().contains("harness_resume"));
    let view: TaskView = serde_json::from_value(
        f.call("harness_resume", json!({ "taskId": ID, "engine": "codex", "consigne": "Corrige le filtre des sessions fermées.", "attachments": [] })).unwrap(),
    )
    .unwrap();
    assert_eq!((view.state, view.engine.as_str()), (TaskState::Starting, "codex"));
    assert_eq!(view.account, None);
    f.settle();
    assert_eq!(f.states().last(), Some(&TaskState::Idle));
}

// « moteurs et modèles »
#[test]
fn moteurs_et_modeles() {
    let f = fresh(7);
    let engines = b(f.client.engines()).unwrap();
    assert_eq!(engines.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["codex", "claude", "opencode"]);
    let models = b(f.client.models(ModelsCall { engine: "claude".into(), ..ModelsCall::default() })).unwrap();
    assert_eq!(models[0].modes, crate::defaults::PERMISSION_MODES.to_vec());
    assert!(err(f.client.models(ModelsCall { engine: "inconnu".into(), ..ModelsCall::default() }))
        .contains("moteur inconnu non branché au harness (codex ou claude ou opencode)"));
}

#[test]
fn catalogue_context_window_kernel_bash_et_v0_4_7() {
    let f = fresh(7);
    let catalog = json!([
        { "id": "m", "name": "M", "description": "", "efforts": [], "defaultEffort": null, "fast": null, "modes": ["ask"], "contextWindow": 131072 },
        { "id": "v0.4.7", "name": "M", "description": "", "efforts": [], "defaultEffort": null, "fast": null, "modes": ["ask"] },
        { "id": "bash", "name": "M", "isDefault": true },
        { "id": "minimal", "name": "M", "contextWindow": 65536 }
    ]);
    let wire = catalog.clone();
    f.mock.set_override("harness_models", Some(Arc::new(move |_, _| {
        let reply = wire.clone();
        Box::pin(async move { Ok(reply) })
    })));
    let models = b(f.client.models(ModelsCall { engine: "grok".into(), ..ModelsCall::default() })).unwrap();
    assert_eq!(models.iter().map(|m| m.context_window).collect::<Vec<_>>(), [Some(131072), None, None, Some(65536)]);
    assert_eq!(json!(models[0]), catalog[0]);
    assert_eq!(json!(models[1]), catalog[1]);
    assert!(json!(models[2]).get("contextWindow").is_none());
}

// « model et effort par message : retenus et signés en fin de tour »
#[test]
fn model_et_effort_par_message() {
    let f = fresh(7);
    f.start_with(json!({ "engine": "codex", "placement": "folder", "permissionMode": "plan", "model": "gpt-6.1-sol" })).unwrap();
    f.settle();
    let last = |f: &Fixture| texts(&f.blocks()).last().cloned().unwrap_or_default();
    // Sans effort : celui par défaut du modèle.
    assert!(last(&f).ends_with("_GPT-6.1 Sol · effort medium_"));
    f.call("harness_send", json!({ "taskId": ID, "consigne": "x y", "attachments": [], "model": "gpt-6.1-mini", "effort": "low" })).unwrap();
    f.settle();
    assert!(last(&f).ends_with("_GPT-6.1 mini · effort low_"));
    assert!(f.call("harness_send", json!({ "taskId": ID, "consigne": "x", "attachments": [], "model": "claude-opus-5-5" })).unwrap_err().contains("modèle inconnu"));
    assert!(f
        .call("harness_send", json!({ "taskId": ID, "consigne": "x", "attachments": [], "model": "gpt-6.1-mini", "effort": "max" }))
        .unwrap_err()
        .contains("effort non proposé"));
}

// « registre : fournisseurs et logos de v0.2.2 »
#[test]
fn registre_fournisseurs_et_logos() {
    let f = fresh(7);
    let engines = b(f.client.engines()).unwrap();
    let rows: Vec<(&str, &str, &str, bool)> = engines.iter().map(|e| (e.id.as_str(), e.provider.as_str(), e.logo.as_str(), e.accounts)).collect();
    assert_eq!(rows, [("codex", "chatgpt", "openai", true), ("claude", "claude", "anthropic", true), ("opencode", "opencode", "opencode", false)]);
}

fn account(f: &Fixture, provider: &str, account: Option<&str>) -> Result<AccountView, String> {
    b(f.client.account(AccountCall { provider: provider.into(), account: account.map(str::to_string), instance: None }))
}

// « comptes : Codex deux connectés, Claude un déconnecté, OpenCode n'a qu'un compte »
#[test]
fn comptes_codex_claude_opencode() {
    let f = fresh(7);
    let codex = b(f.client.engine_accounts(EngineCall { engine: "codex".into() })).unwrap();
    let rows: Vec<(String, Option<String>, bool)> = codex.iter().map(|a| (a.account.id.clone(), a.account.label.clone(), a.account.borrowed)).collect();
    assert_eq!(rows, vec![("default".into(), Some("Personal".into()), false), ("travail-4k9m2x".into(), Some("Work".into()), false)]);
    let claude = b(f.client.engine_accounts(EngineCall { engine: "claude".into() })).unwrap();
    let views: Vec<AccountView> = claude.iter().map(|a| account(&f, "claude", Some(&a.account.id)).unwrap()).collect();
    assert_eq!(
        views.iter().map(|v| (v.account.clone().unwrap(), v.connected)).collect::<Vec<_>>(),
        vec![("default".to_string(), true), ("client-atelier-7p2x9d".to_string(), false)]
    );
    assert_eq!((views[0].email.as_deref(), views[0].plan.as_deref(), views[0].live, views[0].error.as_deref(), views[0].borrowed), (Some("perso@exemple.fr"), Some("max"), true, None, false));
    assert_eq!((views[1].email.as_deref(), views[1].plan.as_deref(), views[1].windows.len()), (None, None, 0));
    assert!(err(f.client.engine_accounts(EngineCall { engine: "opencode".into() })).contains("OpenCode n’a qu’un compte"));
    // Un compte inconnu se lit avec son erreur, sans rejet.
    assert!(account(&f, "claude", Some("parti-000000")).unwrap().error.unwrap().contains("n’existe pas sur cette machine"));
    assert!(account(&f, "anthropic", None).unwrap_err().contains("fournisseur inconnu"));
}

// « comptes de démonstration (INSER_MOCK_ACCOUNTS) : un par moteur, deux Claude, l'un sans quotas »
#[test]
fn comptes_de_demonstration() {
    use crate::harness::mock::fixtures::{AccountsFixture, NO_QUOTAS};
    assert_eq!(AccountsFixture::parse(None), AccountsFixture::Default);
    assert_eq!(AccountsFixture::parse(Some("inconnu")), AccountsFixture::Default);
    assert_eq!(AccountsFixture::parse(Some(" two-claude ")), AccountsFixture::TwoClaude);
    let with = |accounts| {
        let f = Fixture::new(MockOptions { instant: true, fixtures: false, seed: Some(7), accounts, ..MockOptions::default() });
        f.subscribe();
        f
    };
    let ids = |f: &Fixture, engine: &str| {
        b(f.client.engine_accounts(EngineCall { engine: engine.into() })).unwrap().into_iter().map(|a| a.account.id).collect::<Vec<_>>()
    };
    let single = with(AccountsFixture::Single);
    assert_eq!((ids(&single, "codex"), ids(&single, "claude")), (vec!["default".to_string()], vec!["default".to_string()]));
    let two = with(AccountsFixture::TwoClaude);
    assert_eq!((ids(&two, "codex"), ids(&two, "claude")), (vec!["default".to_string()], vec!["cli".to_string(), "default".to_string()]));
    let cli = account(&two, "claude", Some("cli")).unwrap();
    assert!(cli.connected && cli.borrowed);
    let max = |v: &AccountView| v.windows.iter().filter_map(|w| w.used).fold(0.0, f64::max);
    assert_eq!((max(&cli), max(&account(&two, "claude", None).unwrap())), (21.0, 47.0));
    let unavailable = with(AccountsFixture::ClaudeUnavailable);
    let personal = account(&unavailable, "claude", None).unwrap();
    assert_eq!((personal.connected, personal.windows.len(), personal.error.as_deref()), (true, 0, Some(NO_QUOTAS)));
    assert_eq!(account(&unavailable, "claude", Some("cli")).unwrap().windows.len(), 2);
}

// « ajouter, renommer, retirer un compte (règles du vrai harness) »
#[test]
fn ajouter_renommer_retirer_un_compte() {
    let f = fresh(7);
    let created = b(f.client.add_engine_account(AccountAddCall { engine: "claude".into(), name: "  Client Nova ".into() })).unwrap();
    assert_eq!((created.label.as_deref(), created.borrowed, created.error.as_deref()), (Some("Client Nova"), false, None));
    let suffix = created.id.strip_prefix("client-nova-").unwrap();
    assert!(suffix.len() == 6 && suffix.bytes().all(|c| c.is_ascii_digit() || c.is_ascii_lowercase()));
    assert!(!account(&f, "claude", Some(&created.id)).unwrap().connected);
    assert!(err(f.client.add_engine_account(AccountAddCall { engine: "claude".into(), name: "  ".into() })).contains("nom de compte invalide"));
    assert!(err(f.client.add_engine_account(AccountAddCall { engine: "claude".into(), name: "x".repeat(61) })).contains("nom de compte invalide"));
    let renamed = b(f.client.rename_engine_account(AccountRenameCall { engine: "claude".into(), account: created.id.clone(), name: "Nova".into() })).unwrap();
    assert_eq!(renamed.label.as_deref(), Some("Nova"));
    let remove = |engine: &str, account: &str| b(f.client.remove_engine_account(AccountRemoveCall { engine: engine.into(), account: account.into() }));
    assert!(remove("claude", "default").unwrap_err().contains("le compte Claude principal ne se retire pas"));
    assert!(remove("codex", "cli").unwrap_err().contains("compte du CLI"));
    remove("claude", &created.id).unwrap();
    assert!(!b(f.client.engine_accounts(EngineCall { engine: "claude".into() })).unwrap().iter().any(|a| a.account.id == created.id));
    assert!(remove("claude", &created.id).unwrap_err().contains("n’existe pas"));
}

// « un compte qu'une session ouverte utilise ne se retire pas »
#[test]
fn un_compte_qu_une_session_ouverte_utilise_ne_se_retire_pas() {
    let f = fresh(7);
    f.start_with(json!({ "engine": "codex", "permissionMode": "plan" })).unwrap();
    let remove = |account: &str| b(f.client.remove_engine_account(AccountRemoveCall { engine: "codex".into(), account: account.into() }));
    assert!(remove("default").unwrap_err().contains("session(s) travaille(nt) avec ce compte"));
    remove("travail-4k9m2x").unwrap();
    f.settle();
}

fn provider(p: &str, account: Option<&str>) -> ProviderCall {
    ProviderCall { provider: p.into(), account: account.map(str::to_string) }
}

// « connexion Claude : lien, puis connecté par le navigateur, sans code »
#[test]
fn connexion_claude() {
    let f = fresh(7);
    let account_id = "client-atelier-7p2x9d";
    let login = f.client.login(LoginCall { provider: "claude".into(), account: Some(account_id.into()), ..Default::default() });
    assert_eq!(b(f.client.login_url(provider("claude", Some(account_id)))).unwrap(), None);
    f.settle();
    assert!(b(f.client.login_url(provider("claude", Some(account_id)))).unwrap().unwrap().starts_with("https://claude.ai/oauth/authorize"));
    assert!(err(f.client.login(LoginCall { provider: "claude".into(), account: Some(account_id.into()), ..Default::default() })).contains("connexion déjà en cours"));
    assert!(err(f.client.logout(provider("claude", Some(account_id)))).contains("connexion à ce compte est en cours"));
    f.mock.browser_answers("claude", account_id);
    assert_eq!(b(login).unwrap(), LoginEnd::Connected);
    assert!(account(&f, "claude", Some(account_id)).unwrap().connected);
    assert_eq!(b(f.client.login_url(provider("claude", Some(account_id)))).unwrap(), None);
}

// « connexion ChatGPT : le navigateur répond seul ; une annulation rend cancelled »
#[test]
fn connexion_chatgpt() {
    let f = fresh(7);
    b(f.client.logout(provider("chatgpt", Some("travail-4k9m2x")))).unwrap();
    assert!(!account(&f, "chatgpt", Some("travail-4k9m2x")).unwrap().connected);
    let login = f.client.login(LoginCall { provider: "chatgpt".into(), account: Some("travail-4k9m2x".into()), ..Default::default() });
    f.settle();
    assert_eq!(b(login).unwrap(), LoginEnd::Connected);
    b(f.client.logout(provider("chatgpt", None))).unwrap();
    let cancelled = f.client.login(LoginCall { provider: "chatgpt".into(), account: None, ..Default::default() });
    b(f.client.login_cancel(provider("chatgpt", None))).unwrap();
    assert_eq!(b(cancelled).unwrap(), LoginEnd::Cancelled);
    f.settle();
    assert!(!account(&f, "chatgpt", None).unwrap().connected);
    assert!(err(f.client.login(LoginCall { provider: "chatgpt".into(), account: Some("cli".into()), ..Default::default() })).contains("compte du CLI"));
    assert!(err(f.client.login(LoginCall { provider: "opencode".into(), account: None, ..Default::default() })).contains("fournisseur inconnu"));
}

fn maintenance(f: &Fixture, engine: &str, refresh: Option<MaintenanceRefresh>) -> Result<EngineMaintenance, String> {
    b(f.client.engine_maintenance(MaintenanceCall { engine: engine.into(), refresh }))
}

// « programmes : Codex de la machine, Claude jamais installé par termorcharness, OpenCode absent »
#[test]
fn programmes_codex_claude_opencode() {
    let f = fresh(7);
    let codex = maintenance(&f, "codex", None).unwrap();
    assert_eq!((codex.source, codex.version.as_deref(), codex.managed.available, codex.managed.installed), (ProgramSource::Machine, Some("0.171.0"), true, false));
    assert!(codex.compatibility.message.as_ref().unwrap().contains("without guaranteed compatibility"));
    let update = codex.update.as_ref().unwrap();
    assert_eq!((update.status, update.can_update, update.target.confirm), (UpdateAdvisory::BehindLatest, true, false));
    assert_eq!(codex.updating, None);
    assert_eq!(maintenance(&f, "codex", Some(MaintenanceRefresh::Manual)).unwrap().updating, Some(false));
    let claude = maintenance(&f, "claude", None).unwrap();
    assert_eq!(claude.managed, ManagedView { available: false, installed: false, version: None, path: None });
    assert!(err(f.client.install_engine(EngineCall { engine: "claude".into() })).contains("ne s’installe pas depuis termorcharness"));
    let opencode = maintenance(&f, "opencode", None).unwrap();
    assert_eq!((opencode.source, opencode.path.as_deref(), opencode.version.as_deref(), opencode.machine.is_none(), opencode.update.is_none()), (ProgramSource::Missing, None, None, true, true));
    assert_eq!((opencode.managed.available, opencode.managed.installed, opencode.managed.version.as_deref()), (true, false, Some("2.2.6")));
    assert!(account(&f, "opencode", None).unwrap_err().contains("pas installé"));
}

// « installer OpenCode : une à la fois, annulable, puis la copie de termorcharness tourne »
#[test]
fn installer_opencode() {
    let f = fresh(7);
    let first = f.client.install_engine(EngineCall { engine: "opencode".into() });
    assert!(err(f.client.install_engine(EngineCall { engine: "codex".into() })).contains("installation déjà en cours"));
    b(f.client.cancel_install()).unwrap();
    assert!(b(first).unwrap_err().contains("installation annulée"));
    assert_eq!(maintenance(&f, "opencode", None).unwrap().source, ProgramSource::Missing);
    let second = f.client.install_engine(EngineCall { engine: "opencode".into() });
    f.settle();
    b(second).unwrap();
    let installed = maintenance(&f, "opencode", None).unwrap();
    assert_eq!((installed.source, installed.version.as_deref(), installed.managed.installed), (ProgramSource::Termorcharness, Some("2.2.6"), true));
    assert_eq!((installed.compatibility.status, installed.compatibility.message.as_deref()), (CompatibilityStatus::Supported, None));
    assert_eq!(installed.path, installed.managed.path);
    let view = account(&f, "opencode", None).unwrap();
    assert!(view.connected);
    assert_eq!(view.configured.unwrap().providers, vec!["anthropic", "openai"]);
    assert_eq!(view.account, None);
}

// « mettre à jour Codex : en arrière-plan, puis last et la nouvelle version »
#[test]
fn mettre_a_jour_codex() {
    let f = fresh(7);
    let started = b(f.client.update_engine(UpdateCall { engine: "codex".into(), confirmed: false })).unwrap();
    assert!(started.update.unwrap().updating);
    assert!(err(f.client.update_engine(UpdateCall { engine: "codex".into(), confirmed: false })).contains("déjà en cours"));
    f.settle();
    let done = maintenance(&f, "codex", None).unwrap();
    let update = done.update.clone().unwrap();
    assert_eq!((update.updating, update.status), (false, UpdateAdvisory::Current));
    let last = update.last.unwrap();
    assert_eq!((last.ok, last.before.as_deref(), last.after.as_deref()), (true, Some("0.171.0"), Some("0.176.0")));
    assert_eq!(done.version.as_deref(), Some("0.176.0"));
    assert!(err(f.client.update_engine(UpdateCall { engine: "opencode".into(), confirmed: false })).contains("pas installé sur cette machine"));
}

// « une mise à jour à confirmer est refusée sans confirmed, sa note pour raison ; une bloquée l'est toujours »
#[test]
fn une_mise_a_jour_a_confirmer() {
    let f = fresh(7);
    let note = "termorcharness ne prendra pas non plus le Codex de la machine après cette mise à jour.";
    f.mock.patch_program("codex", |p| {
        if let Some(u) = p.update.as_mut() {
            u.target.afterwards = Afterwards::Unchanged;
            u.target.note = Some(note.into());
            u.target.confirm = true;
        }
    });
    assert!(err(f.client.update_engine(UpdateCall { engine: "codex".into(), confirmed: false })).contains(note));
    assert!(b(f.client.update_engine(UpdateCall { engine: "codex".into(), confirmed: true })).unwrap().update.unwrap().updating);
    f.settle();
    f.mock.patch_program("claude", |p| {
        if let Some(u) = p.update.as_mut() {
            u.blocked = Some("la dernière version publiée ne marche pas avec cette version de termorcharness : …".into());
        }
    });
    assert!(err(f.client.update_engine(UpdateCall { engine: "claude".into(), confirmed: true })).contains("ne marche pas"));
}

// « pas de mise à jour pendant qu'une session du moteur travaille »
#[test]
fn pas_de_mise_a_jour_pendant_qu_une_session_travaille() {
    let f = fresh(7);
    f.start_with(json!({ "engine": "codex" })).unwrap();
    assert!(err(f.client.update_engine(UpdateCall { engine: "codex".into(), confirmed: false })).contains("1 session(s) de Codex travaille(nt)"));
    f.settle();
    assert!(b(f.client.update_engine(UpdateCall { engine: "codex".into(), confirmed: false })).unwrap().update.unwrap().updating);
    f.settle();
}

fn instance(views: &[InstanceView], id: &str) -> InstanceView {
    views.iter().find(|v| v.id == id).cloned().unwrap()
}

// « instances : login du CLI, instance par défaut, comptes puis clés par création, moteur par moteur »
#[test]
fn instances_dans_l_ordre_du_registre() {
    let f = Fixture::new(MockOptions { instant: true, seed: Some(7), ..MockOptions::default() });
    let views = b(f.client.provider_instances()).unwrap();
    assert_eq!(
        views.iter().map(|v| v.id.as_str()).collect::<Vec<_>>(),
        ["codex-cli", "codex", "codex-travail-4k9m2x", "codex-openrouter", "claude-cli", "claude", "claude-client-atelier-7p2x9d", "claude-cle-equipe", "opencode"]
    );
    let cli = instance(&views, "claude-cli");
    assert_eq!((cli.borrowed, cli.default, cli.label.as_deref(), cli.auth, cli.endpoint), (true, false, None, AuthMethod::Subscription, None));
    let claude = instance(&views, "claude");
    assert_eq!((claude.default, claude.label.as_deref(), claude.availability.clone()), (true, None, InstanceAvailability::Ready));
    let atelier = instance(&views, "claude-client-atelier-7p2x9d");
    assert_eq!((atelier.legacy_account.as_deref(), atelier.label.as_deref()), (Some("client-atelier-7p2x9d"), Some("Client Atelier")));
    let equipe = instance(&views, "claude-cle-equipe");
    assert_eq!((equipe.auth, equipe.endpoint, equipe.legacy_account.as_deref()), (AuthMethod::ApiKey, Some(ApiEndpointId::Anthropic), None));
    assert_eq!(
        instance(&views, "codex-openrouter").availability,
        InstanceAvailability::Unavailable("OPENROUTER_API_KEY : clé absente du coffre de la machine".into())
    );
    let opencode = instance(&views, "opencode");
    assert_eq!((opencode.auth, opencode.default), (AuthMethod::AgentProviders, true));
    // Jamais de secret dans ce qui sort.
    let text = serde_json::to_string(&views).unwrap().to_lowercase();
    assert!(!text.contains("apikey") && !text.contains("secret") && !text.contains("sk-"));
}

fn add_instance(f: &Fixture, call: serde_json::Value) -> Result<InstanceView, String> {
    f.call("harness_provider_instance_add", call).and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
}

// « instances : une clé d'API ajoutée est prête, son id vient du nom, jamais redonné ; la clé ne ressort pas »
#[test]
fn instances_une_cle_d_api_ajoutee_est_prete() {
    let f = fresh(7);
    let key = "sk-ant-api03-0123456789abcdef";
    let added = add_instance(&f, json!({ "driver": "claude", "label": " Clé Équipe ", "auth": "api-key", "apiKey": key })).unwrap();
    assert_eq!((added.id.as_str(), added.label.as_deref(), added.auth, added.endpoint, added.availability.clone()), ("claude-cle-equipe", Some("Clé Équipe"), AuthMethod::ApiKey, Some(ApiEndpointId::Anthropic), InstanceAvailability::Ready));
    assert!(!serde_json::to_string(&added).unwrap().contains(key));
    let again = add_instance(&f, json!({ "driver": "claude", "label": "Clé équipe", "auth": "api-key", "endpoint": "openrouter", "apiKey": key })).unwrap();
    assert_eq!((again.id.as_str(), again.endpoint), ("claude-cle-equipe-2", Some(ApiEndpointId::Openrouter)));
    b(f.client.remove_provider_instance(InstanceRemoveCall { instance: "claude-cle-equipe".into() })).unwrap();
    let third = add_instance(&f, json!({ "driver": "claude", "label": "Clé équipe", "auth": "api-key", "apiKey": key })).unwrap();
    assert_eq!(third.id, "claude-cle-equipe-3");
    assert!(err(f.client.update_provider_instance(InstanceUpdate { instance: "claude-cle-equipe".into(), label: Some("x".into()), ..InstanceUpdate::default() }))
        .contains("l’instance claude-cle-equipe a été retirée"));
    assert!(!serde_json::to_string(&b(f.client.provider_instances()).unwrap()).unwrap().contains(key));
}

// « instances : refus du vrai harness, sans jamais citer la clé »
#[test]
fn instances_refus_du_vrai_harness() {
    let f = fresh(7);
    let key = "sk-proj-secret-value-123456";
    let refusals = [
        (json!({ "driver": "gemini", "label": "x", "auth": "api-key", "apiKey": key }), "moteur gemini non branché au harness"),
        (json!({ "driver": "claude", "label": "  ", "auth": "api-key", "apiKey": key }), "nom d’instance invalide"),
        (json!({ "driver": "claude", "label": "x".repeat(65), "auth": "api-key", "apiKey": key }), "nom d’instance invalide"),
        (json!({ "driver": "opencode", "label": "x", "auth": "api-key", "apiKey": key }), "OpenCode ne prend pas cette méthode de connexion en charge"),
        (json!({ "driver": "opencode", "label": "x", "auth": "agent-providers" }), "les fournisseurs de OpenCode se connectent dans son terminal"),
        (json!({ "driver": "claude", "label": "x", "auth": "subscription", "apiKey": key }), "une clé d’API ne va pas avec un abonnement"),
        (json!({ "driver": "claude", "label": "x", "auth": "api-key", "endpoint": "openai", "apiKey": key }), "Claude Code n’atteint pas ce point d’accès"),
        (json!({ "driver": "claude", "label": "x", "auth": "api-key", "apiKey": "   " }), "clé d’API absente"),
        (json!({ "driver": "claude", "label": "x", "auth": "api-key", "apiKey": format!("{key}\ny") }), "caractère de contrôle"),
        (json!({ "driver": "claude", "label": "x", "auth": "api-key", "apiKey": "k".repeat(513) }), "plus de 512 octets"),
    ];
    for (call, error) in refusals {
        let failure = add_instance(&f, call).unwrap_err();
        assert!(failure.contains(error), "{failure}");
        assert!(!failure.contains(key));
    }
    assert!(f
        .call("harness_provider_endpoint_add", json!({ "label": "x", "baseUrl": "https://api.exemple.dev/v1", "apiKey": key }))
        .unwrap_err()
        .contains("le drapeau providers.declarative est coupé"));
}

// « instances : un abonnement ajouté est un compte du moteur, renommé et retiré par lui »
#[test]
fn instances_un_abonnement_ajoute_est_un_compte() {
    let f = fresh(7);
    let added = add_instance(&f, json!({ "driver": "codex", "label": "Client Nova", "auth": "subscription" })).unwrap();
    let legacy = added.legacy_account.clone().unwrap();
    assert!(legacy.starts_with("client-nova-") && legacy.len() == "client-nova-".len() + 6);
    assert_eq!(added.id, format!("codex-{legacy}"));
    let ids = |f: &Fixture| b(f.client.engine_accounts(EngineCall { engine: "codex".into() })).unwrap();
    assert!(ids(&f).iter().any(|a| a.account.id == legacy));
    let renamed = b(f.client.update_provider_instance(InstanceUpdate { instance: added.id.clone(), label: Some("Nova".into()), ..InstanceUpdate::default() })).unwrap();
    assert_eq!(renamed.label.as_deref(), Some("Nova"));
    assert_eq!(ids(&f).iter().find(|a| a.account.id == legacy).unwrap().account.label.as_deref(), Some("Nova"));
    b(f.client.remove_provider_instance(InstanceRemoveCall { instance: added.id })).unwrap();
    assert!(!ids(&f).iter().any(|a| a.account.id == legacy));
}

// « instances : désactiver, renommer une implicite, remplacer une clé ; défaut et CLI ne se retirent pas »
#[test]
fn instances_desactiver_renommer_remplacer() {
    let f = Fixture::new(MockOptions { instant: true, seed: Some(7), ..MockOptions::default() });
    let update = |u: InstanceUpdate| b(f.client.update_provider_instance(u));
    assert_eq!(update(InstanceUpdate { instance: "claude".into(), enabled: Some(false), ..InstanceUpdate::default() }).unwrap().availability, InstanceAvailability::Disabled);
    assert_eq!(update(InstanceUpdate { instance: "claude-cli".into(), label: Some("Mon login".into()), ..InstanceUpdate::default() }).unwrap().label.as_deref(), Some("Mon login"));
    assert!(update(InstanceUpdate { instance: "claude".into(), api_key: Some("sk-ant-0123456789".into()), ..InstanceUpdate::default() })
        .unwrap_err()
        .contains("l’instance claude n’a pas de clé d’API"));
    let fixed = update(InstanceUpdate { instance: "codex-openrouter".into(), api_key: Some("sk-or-v1-0123456789".into()), ..InstanceUpdate::default() }).unwrap();
    assert_eq!(fixed.availability, InstanceAvailability::Ready);
    assert!(update(InstanceUpdate { instance: "Claude".into(), ..InstanceUpdate::default() }).unwrap_err().contains("identifiant d’instance invalide"));
    assert!(update(InstanceUpdate { instance: "claude-inconnue".into(), ..InstanceUpdate::default() }).unwrap_err().contains("instance claude-inconnue inconnue sur cette machine"));
    assert!(err(f.client.remove_provider_instance(InstanceRemoveCall { instance: "claude".into() })).contains("l’instance par défaut de Claude Code ne se retire pas : désactive-la"));
    assert!(err(f.client.remove_provider_instance(InstanceRemoveCall { instance: "codex-cli".into() })).contains("le compte du CLI appartient à son programme"));
}

// « instances : une session ouverte sur une clé empêche son retrait ; une instance non prête ne démarre rien »
#[test]
fn instances_une_session_ouverte_sur_une_cle() {
    let f = Fixture::new(MockOptions { instant: true, live: false, seed: Some(7), ..MockOptions::default() });
    f.subscribe();
    f.start_with(json!({ "permissionMode": "plan", "taskId": "desk-1795942800000-key001", "instance": "claude-cle-equipe" })).unwrap();
    assert!(err(f.client.remove_provider_instance(InstanceRemoveCall { instance: "claude-cle-equipe".into() })).contains("1 session(s) travaille(nt) avec cette instance"));
    assert!(f
        .start_with(json!({ "permissionMode": "plan", "engine": "codex", "taskId": "desk-1795942800000-key002", "instance": "codex-openrouter" }))
        .unwrap_err()
        .contains("instance codex-openrouter indisponible : OPENROUTER_API_KEY : clé absente du coffre de la machine"));
    b(f.client.close(TaskCall::new("desk-1795942800000-key001"))).unwrap();
    b(f.client.remove_provider_instance(InstanceRemoveCall { instance: "claude-cle-equipe".into() })).unwrap();
    f.settle();
}

// « MCP : serveurs de l'utilisateur triés, jamais une valeur ; projets décidés, en lecture seule »
#[test]
fn mcp_serveurs_de_l_utilisateur_et_projets() {
    let f = Fixture::new(MockOptions { instant: true, seed: Some(7), ..MockOptions::default() });
    let settings = b(f.client.mcp_servers(McpServersCall::default())).unwrap();
    assert!(settings.file.ends_with("mcp.json"));
    assert_eq!(settings.servers.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["docs", "fetch", "github"]);
    let (docs, fetch, github) = (&settings.servers[0], &settings.servers[1], &settings.servers[2]);
    assert_eq!((docs.transport.as_str(), docs.target.as_str()), ("http", "https://mcp.docs.exemple.dev/mcp"));
    assert_eq!((docs.headers.clone(), docs.variables.clone(), docs.missing.clone()), (vec!["Authorization".to_string()], vec!["DOCS_TOKEN".to_string()], vec!["DOCS_TOKEN".to_string()]));
    assert_eq!((fetch.transport.as_str(), fetch.network, fetch.disabled, fetch.target.as_str()), ("stdio", true, true, "uvx mcp-server-fetch"));
    assert_eq!((github.env.clone(), github.missing.len(), github.disabled), (vec!["GITHUB_TOKEN".to_string()], 0, false));
    assert_eq!(
        settings.projects.iter().map(|p| (p.project.as_str(), p.state)).collect::<Vec<_>>(),
        [("C:\\Projets\\atelier-api", TrustState::Trusted), ("C:\\Projets\\inser", TrustState::Changed)]
    );
    let sentry = &settings.projects[1].servers[1];
    assert_eq!(
        (sentry.server.source.as_str(), sentry.server.transport.as_str(), sentry.trusted, sentry.server.target.as_str()),
        (".claude/settings.json", "sse", false, "https://mcp.sentry.dev/sse?token=***")
    );
}

// « MCP : ajouter (règles du format commun), couper, tester, retirer ; les valeurs ne ressortent jamais »
#[test]
fn mcp_ajouter_couper_tester_retirer() {
    let f = fresh(7);
    let token = "ghp_0123456789abcdefghijklmn";
    f.call(
        "harness_mcp_add",
        json!({ "name": "github", "config": { "command": "npx", "args": ["-y", "@modelcontextprotocol/server-github", "--token", token], "env": { "GITHUB_TOKEN": token } } }),
    )
    .unwrap();
    let listed = b(f.client.mcp_servers(McpServersCall { folders: None })).unwrap();
    assert!(!serde_json::to_string(&listed).unwrap().contains(token));
    assert_eq!(listed.servers[0].target, "npx -y @modelcontextprotocol/server-github --token ***");
    assert_eq!(listed.servers[0].env, vec!["GITHUB_TOKEN"]);
    let add = |name: &str, config: serde_json::Value| f.call("harness_mcp_add", json!({ "name": name, "config": config }));
    assert!(add("github", json!({ "command": "npx" })).unwrap_err().contains("serveurs MCP : un serveur github existe déjà"));
    assert!(add("a b", json!({ "command": "x" })).unwrap_err().contains("nom de serveur invalide « a b »"));
    assert!(add("x", json!({})).unwrap_err().contains("x : command (stdio) ou url (http, sse) attendu"));
    assert!(add("x", json!({ "command": "x", "type": "sse" })).unwrap_err().contains("une commande va avec le type stdio"));
    assert!(add("x", json!({ "command": "" })).unwrap_err().contains("x : commande vide"));
    let probe = |name: &str| b(f.client.probe_mcp_server(McpNameCall { name: name.into() }));
    let p = probe("github").unwrap();
    assert_eq!(p.error, None);
    assert!(p.tools.iter().any(|t| t.name == "create_issue"));
    b(f.client.enable_mcp_server(McpEnableCall { name: "github".into(), enabled: false })).unwrap();
    assert!(b(f.client.mcp_servers(McpServersCall::default())).unwrap().servers[0].disabled);
    assert_eq!(probe("github").unwrap().error.as_deref(), Some("serveur coupé"));
    b(f.client.enable_mcp_server(McpEnableCall { name: "github".into(), enabled: true })).unwrap();
    add("docs", json!({ "url": "https://h.exemple.dev/mcp", "headers": { "Authorization": "Bearer ${DOCS_TOKEN}" } })).unwrap();
    assert_eq!(probe("docs").unwrap().error.as_deref(), Some("docs : variable DOCS_TOKEN absente sur cette machine"));
    b(f.client.remove_mcp_server(McpNameCall { name: "github".into() })).unwrap();
    assert!(err(f.client.remove_mcp_server(McpNameCall { name: "github".into() })).contains("serveurs MCP : pas de serveur github"));
    assert!(probe("github").unwrap_err().contains("pas de serveur github"));
}

// « MCP : la fenêtre masque ce qui ressemble à un secret dans une commande ou une URL »
#[test]
fn mcp_la_fenetre_masque_les_secrets() {
    let v = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        redact_command(&v(&["srv", "--api-key=sk-live-0123456789", "GITHUB_TOKEN=x", "--auth", "--port", "8080"])),
        v(&["srv", "--api-key=***", "GITHUB_TOKEN=***", "--auth", "--port", "8080"])
    );
    assert_eq!(redact_command(&v(&["npx", "--token", "abc123", "ghp_0123456789abcdefghij"])), v(&["npx", "--token", "***", "***"]));
    assert_eq!(redact_url("https://user:pw@mcp.example.com/sse?key=abc&page=2#x"), "https://***@mcp.example.com/sse?key=***&page=2#x");
    assert_eq!(redact_url("http://127.0.0.1:8080/mcp"), "http://127.0.0.1:8080/mcp");
}

fn set_limit(f: &Fixture, engine: &str, limit: serde_json::Value) -> Result<PlacesView, String> {
    f.call("harness_set_engine_limit", json!({ "engine": engine, "limit": limit })).and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
}

// « places : chaque moteur du registre, sa limite, ses tours ; limites de 1 à 8 ou sans »
#[test]
fn places_chaque_moteur_du_registre() {
    let f = Fixture::new(MockOptions { instant: true, live: false, seed: Some(7), ..MockOptions::default() });
    let view = b(f.client.engine_places()).unwrap();
    assert_eq!((view.min_limit, view.max_limit, view.error.as_deref()), (1, 8, None));
    assert!(view.file.ends_with("engine-limits.json"));
    assert_eq!(view.engines.iter().map(|e| (e.engine.as_str(), e.limit)).collect::<Vec<_>>(), [("codex", None), ("claude", Some(3)), ("opencode", None)]);
    // Démo : une tâche Codex attend une carte (elle tient sa place), une tâche Claude tourne.
    assert_eq!(view.engines[0].running, vec!["desk-1795939200000-5f61b0"]);
    assert_eq!(view.engines[1].running, vec!["desk-1795941000000-9a2c44"]);
    assert_eq!(set_limit(&f, "codex", json!(2)).unwrap().engines[0].limit, Some(2));
    assert_eq!(set_limit(&f, "claude", json!(null)).unwrap().engines[1].limit, None);
    assert!(set_limit(&f, "codex", json!(9)).unwrap_err().contains("une limite de places va de 1 à 8, ou sans limite : pas 9"));
    assert!(set_limit(&f, "codex", json!(0)).unwrap_err().contains("pas 0"));
    assert!(set_limit(&f, "codex", json!(1.5)).unwrap_err().contains("expected usize"));
    assert!(set_limit(&f, "gemini", json!(2)).unwrap_err().contains("moteur gemini non branché au harness"));
    // Une limite plus basse n'arrête pas le tour qui tourne.
    assert_eq!(set_limit(&f, "codex", json!(1)).unwrap().engines[0].running.len(), 1);
}

fn set_flag(f: &Fixture, name: &str, on: serde_json::Value) -> Result<Vec<FlagView>, String> {
    f.call("harness_flag_set", json!({ "name": name, "on": on })).and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
}

// « drapeaux : la liste réelle de flags.rs, appliquée à l'ouverture ; le fichier change `next`, pas `on` »
#[test]
fn drapeaux_la_liste_reelle() {
    let written: Arc<Mutex<Vec<std::collections::BTreeMap<String, bool>>>> = Arc::default();
    let w = written.clone();
    let f = Fixture::new(MockOptions {
        instant: true,
        fixtures: false,
        flags_env: Some("kernel.rlm".into()),
        on_flags_file: Some(Arc::new(move |file| w.lock().push(file.clone()))),
        ..MockOptions::default()
    });
    let flags = b(f.client.flags()).unwrap();
    assert_eq!(flags.len(), 41);
    assert_eq!(
        (flags[0].name.as_str(), flags[0].stage, flags[0].on, flags[0].source, flags[0].next, flags[0].settable),
        ("claude.sdk", FlagStage::Beta, true, FlagSource::Default, true, false)
    );
    assert_eq!(flags.last().unwrap().name, "changes.publish");
    let mut settable: Vec<&str> = flags.iter().filter(|f| f.settable).map(|f| f.name.as_str()).collect();
    settable.sort();
    assert_eq!(
        settable,
        ["changes.publish", "changes.rebase", "claude.auto_classifier", "extensions", "memory.notes", "plan.combine", "providers.declarative", "quota.fallback", "quota.wait", "schedules", "secrets.broker", "web.access"]
    );
    let rlm = flags.iter().find(|f| f.name == "kernel.rlm").unwrap();
    assert_eq!((rlm.on, rlm.source, rlm.next), (true, FlagSource::Env, true));
    let after = set_flag(&f, "schedules", json!(true)).unwrap();
    let schedules = after.iter().find(|f| f.name == "schedules").unwrap();
    assert_eq!((schedules.on, schedules.source, schedules.next), (false, FlagSource::Default, true));
    assert_eq!(written.lock().last().unwrap(), &flags_map(&[("schedules", true)]));
    assert!(!set_flag(&f, "schedules", json!(null)).unwrap().iter().find(|f| f.name == "schedules").unwrap().next);
    assert!(written.lock().last().unwrap().is_empty());
    assert!(set_flag(&f, "engine.sandbox", json!(false)).unwrap_err().contains(
        "le flag engine.sandbox ne se règle pas depuis la fenêtre : il se choisit sur la machine (flags.json, ORCHARNESS_KERNEL_FLAGS ou --flag)"
    ));
    assert!(set_flag(&f, "nope", json!(true)).unwrap_err().contains("flag inconnu : nope (voir les drapeaux dans Réglages)"));
}

#[test]
fn descriptions_des_drapeaux_de_demo_sans_changer_le_contrat() {
    use crate::harness::mock::FLAG_SPECS;
    use inser_core::i18n::{Language, with_language};

    let f = fresh(7);
    let read = || b(f.client.flags()).unwrap();
    let english = read();
    let french = with_language(Language::French, read);
    assert_eq!(english.len(), FLAG_SPECS.len());
    assert_eq!(french.len(), FLAG_SPECS.len());
    assert!(english[0].summary.contains("public SDK"));
    assert!(french[0].summary.contains("SDK public"));
    for ((en, fr), spec) in english.iter().zip(&french).zip(FLAG_SPECS) {
        assert_eq!(en.name, spec.name);
        assert_eq!(fr.name, spec.name);
        assert_ne!(en.summary, fr.summary, "{}", spec.name);
        assert!(!en.summary.is_empty());
        let expected = spec.summary.split_whitespace().filter(|w| *w != "+").collect::<Vec<_>>().join(" ");
        if spec.name == "changes.publish" {
            assert!(en.summary.contains("orcharness/<name>") && !en.summary.contains("termorcharness/"));
            assert_eq!(fr.summary, expected.replace("termorcharness/", "orcharness/"));
        } else {
            assert_eq!(fr.summary, expected, "{}", spec.name);
        }
        for flag in [en, fr] {
            assert!(!flag.summary.split_whitespace().any(|w| w == "+"), "{}", flag.name);
        }
        assert_eq!((en.stage, en.settable, en.on, en.next, en.source), (fr.stage, fr.settable, fr.on, fr.next, fr.source));
    }
}

fn flags_map(pairs: &[(&str, bool)]) -> std::collections::BTreeMap<String, bool> {
    pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
}

// « drapeaux : le fichier de la machine est lu au démarrage ; un nom ou une valeur invalide l'empêche »
#[test]
fn drapeaux_le_fichier_de_la_machine() {
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, flags_file: flags(&[("web.access", false)]), ..MockOptions::default() });
    let web = b(f.client.flags()).unwrap().into_iter().find(|f| f.name == "web.access").unwrap();
    assert_eq!((web.on, web.source, web.next), (false, FlagSource::File, false));
    let refused = |env: &str| MockHarness::try_new(MockOptions { flags_env: Some(env.into()), ..MockOptions::default() }).unwrap_err();
    assert!(refused("nope=on").contains("ORCHARNESS_KERNEL_FLAGS : flag inconnu : nope"));
    for rpc_protocol in [None, Some(2)] {
        let options = MockOptions { rpc_protocol, flags_env: Some("nope=on".into()), ..MockOptions::default() };
        assert!(MockHarness::try_new(options).unwrap_err().contains("TERMORCHARNESS_FLAGS : flag inconnu : nope"));
    }
    assert!(refused("schedules=peut-être").contains("valeur peut-être invalide"));
}

fn endpoint(f: &Fixture, call: serde_json::Value) -> Result<InstanceView, String> {
    f.call("harness_provider_endpoint_add", call).and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
}

// « point d'accès : derrière providers.declarative, lu sans redémarrage ; la clé ne ressort jamais »
#[test]
fn point_d_acces_derriere_providers_declarative() {
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, ..MockOptions::default() });
    let key = "sk-compat-0123456789abcdef";
    let add = json!({ "label": "Passerelle", "baseUrl": " https://llm.exemple.dev/v1 ", "apiKey": key });
    assert!(endpoint(&f, add.clone()).unwrap_err().contains("instance déclarative : le drapeau providers.declarative est coupé sur cette machine"));
    set_flag(&f, "providers.declarative", json!(true)).unwrap();
    let added = endpoint(&f, add.clone()).unwrap();
    assert_eq!(
        (added.id.as_str(), added.driver.as_str(), added.auth, added.endpoint, added.base_url.as_deref(), added.availability.clone()),
        ("openai-compatible-passerelle", "openai-compatible", AuthMethod::ApiKey, None, Some("https://llm.exemple.dev/v1"), InstanceAvailability::Ready)
    );
    assert!(!serde_json::to_string(&b(f.client.provider_instances()).unwrap()).unwrap().contains(key));
    let with = |k: &str, v: serde_json::Value| {
        let mut c = add.clone();
        c[k] = v;
        c
    };
    let refusals = [
        (with("baseUrl", json!("http://llm.exemple.dev/v1")), "baseUrl en http:// refusée, termorcharness n’envoie une clé qu’en https://"),
        (with("baseUrl", json!("https://moi:secret@llm.exemple.dev")), "baseUrl ne porte pas d’identifiants"),
        (with("baseUrl", json!("https://llm.exemple.dev/v1?x=1")), "baseUrl sans paramètres ni fragment"),
        (with("baseUrl", json!("llm")), "baseUrl illisible"),
        (with("models", json!([])), "de 1 à 256 modèles déclarés"),
        (with("models", json!([{ "id": "a b" }])), "identifiant de modèle invalide"),
        (with("apiKey", json!(" ")), "clé d’API absente"),
        (with("label", json!("")), "nom d’instance invalide"),
    ];
    for (call, error) in refusals {
        let failure = endpoint(&f, call).unwrap_err();
        assert!(failure.contains(error), "{failure}");
        assert!(!failure.contains(key));
    }
    // Coupé à nouveau : l'instance reste listée, indisponible, sans adresse.
    set_flag(&f, "providers.declarative", json!(null)).unwrap();
    let listed = instance(&b(f.client.provider_instances()).unwrap(), &added.id);
    assert_eq!(listed.availability, InstanceAvailability::Unavailable("moteur « openai-compatible » inconnu de cette version de termorcharness".into()));
    b(f.client.remove_provider_instance(InstanceRemoveCall { instance: added.id })).unwrap();
}

// « moteur openai-compatible : dans harness_engines drapeau allumé, refusé partout où le registre seul répond »
#[test]
fn moteur_openai_compatible() {
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, ..MockOptions::default() });
    let refused = "moteur openai-compatible non branché au harness (codex ou claude ou opencode)";
    let ids = |f: &Fixture| b(f.client.engines()).unwrap().into_iter().map(|e| e.id).collect::<Vec<_>>();
    assert_eq!(ids(&f), ["codex", "claude", "opencode"]);
    let models = |f: &Fixture, instance: Option<&str>| {
        b(f.client.models(ModelsCall { engine: "openai-compatible".into(), account: None, instance: instance.map(str::to_string) }))
    };
    assert!(models(&f, None).unwrap_err().contains(refused));
    set_flag(&f, "providers.declarative", json!(true)).unwrap();
    let engines = b(f.client.engines()).unwrap();
    assert_eq!(engines.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["codex", "claude", "opencode", "openai-compatible"]);
    assert_eq!(
        serde_json::to_value(engines.last().unwrap()).unwrap(),
        json!({
            "id": "openai-compatible", "name": "OpenAI compatible", "logo": "openai-compatible", "provider": "openai-compatible",
            "providerName": "OpenAI-compatible endpoint", "accounts": false, "modeNames": {}, "trial": false,
            "isolation": "kernel", "apiEndpoints": [], "api": true
        })
    );
    // Ni programme, ni comptes, ni limite.
    assert!(maintenance(&f, "openai-compatible", None).unwrap_err().contains(refused));
    assert!(err(f.client.engine_accounts(EngineCall { engine: "openai-compatible".into() })).contains(refused));
    assert!(err(f.client.install_engine(EngineCall { engine: "openai-compatible".into() })).contains(refused));
    assert!(set_limit(&f, "openai-compatible", json!(2)).unwrap_err().contains(refused));
    assert_eq!(b(f.client.engine_places()).unwrap().engines.iter().map(|p| p.engine.as_str()).collect::<Vec<_>>(), ["codex", "claude", "opencode"]);
    // Pas d'instance implicite : ni catalogue ni tâche sans instance.
    assert!(models(&f, None).unwrap_err().contains("instance default inconnue sur cette machine"));
    let task = json!({ "engine": "openai-compatible", "taskId": "desk-1795942800000-oc0001" });
    assert!(f.start_with(task).unwrap_err().contains("instance openai-compatible inconnue sur cette machine"));
    let listed = endpoint(
        &f,
        json!({ "label": "Groq", "baseUrl": "https://api.groq.com/openai/v1", "models": [{ "id": "llama-3.3-70b", "name": "Llama 3.3 70B", "contextTokens": 131072 }, { "id": "qwen-qwq" }], "apiKey": "gsk-0123456789abcdef" }),
    )
    .unwrap();
    let discover = endpoint(&f, json!({ "label": "Passerelle", "baseUrl": "https://llm.exemple.dev/v1", "apiKey": "sk-0123456789abcdef" })).unwrap();
    let all = ["auto", "plan", "full"];
    assert_eq!(
        serde_json::to_value(models(&f, Some(&listed.id)).unwrap()).unwrap(),
        json!([
            { "id": "llama-3.3-70b", "name": "Llama 3.3 70B", "description": "Via Groq · 131K context", "contextWindow": 131072, "efforts": [], "defaultEffort": null, "fast": null, "modes": all },
            { "id": "qwen-qwq", "name": "qwen-qwq", "description": "Via Groq", "efforts": [], "defaultEffort": null, "fast": null, "modes": all }
        ])
    );
    assert!(models(&f, Some(&discover.id)).unwrap_err().contains("Passerelle injoignable"));
    assert!(models(&f, Some("codex")).unwrap_err().contains("instance codex inconnue sur cette machine"));
    assert!(f
        .start_with(json!({ "engine": "openai-compatible", "taskId": "desk-1795942800000-oc0002", "instance": listed.id, "model": "gpt-x" }))
        .unwrap_err()
        .contains("modèle inconnu"));
    // Allumé depuis l'ouverture du harness seulement : la tâche part, son moteur refuse de démarrer.
    f.subscribe();
    let view = f.start_with(json!({ "engine": "openai-compatible", "taskId": "desk-1795942800000-oc0003", "instance": listed.id, "model": "qwen-qwq" })).unwrap();
    assert_eq!((view.engine.as_str(), view.instance.as_str(), view.isolation, view.state), ("openai-compatible", listed.id.as_str(), Some(Isolation::Kernel), TaskState::Starting));
    f.settle();
    let t = &f.mock.snapshot().tasks[0];
    assert_eq!(t.state, TaskState::Failed);
    assert!(t.error.as_ref().unwrap().contains("pour ce harness (activé depuis son ouverture ? relance termorcharness)"));

    // Drapeau allumé à l'ouverture : un tour complet sur l'instance, et une place tenue pendant le tour.
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, flags_file: flags(&[("providers.declarative", true)]), ..MockOptions::default() });
    let ready = endpoint(&f, json!({ "label": "Groq", "baseUrl": "https://api.groq.com/openai/v1", "models": [{ "id": "llama-3.3-70b" }], "apiKey": "gsk-0123456789abcdef" })).unwrap();
    f.start_with(json!({ "engine": "openai-compatible", "taskId": "desk-1795942800000-oc0004", "instance": ready.id, "model": "llama-3.3-70b" })).unwrap();
    assert_eq!(
        b(f.client.engine_places()).unwrap().engines.last().unwrap(),
        &EnginePlaces { engine: "openai-compatible".into(), limit: None, running: vec!["desk-1795942800000-oc0004".into()], queued: vec![] }
    );
    f.settle();
    let t = &f.mock.snapshot().tasks[0];
    assert_eq!((t.state, t.error.as_deref()), (TaskState::Idle, None));
    // Coupé : de nouveau inconnu, comme avant le pilote.
    set_flag(&f, "providers.declarative", json!(false)).unwrap();
    assert!(!ids(&f).iter().any(|e| e == "openai-compatible"));
    assert!(models(&f, Some(&ready.id)).unwrap_err().contains(refused));
}

const COORDINATOR: &str = "desk-1795942800000-pool01";

// « budget partagé : refusé tant que orchestration.pool est coupé à l'ouverture, comme le harness le dit »
#[test]
fn budget_partage_refuse_tant_que_le_drapeau_est_coupe() {
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, ..MockOptions::default() });
    assert!(err(f.client.budget_pool(TaskCall::new(COORDINATOR))).contains("Le flag orchestration.pool est désactivé"));
    assert!(err(f.client.set_budget(BudgetSet { task_id: COORDINATOR.into(), tokens: Some(1000), usd: None, shared: true })).contains("Le flag orchestration.pool est désactivé"));
    assert!(set_flag(&f, "orchestration.pool", json!(true)).unwrap_err().contains("ne se règle pas depuis la fenêtre"));
}

// « budget partagé : plafonds, refus du harness, consommation des tours, tour refusé une fois dépassé »
#[test]
fn budget_partage_plafonds_et_refus() {
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, live: false, flags_env: Some("orchestration.pool=on".into()), ..MockOptions::default() });
    f.subscribe();
    assert!(err(f.client.budget_pool(TaskCall::new(COORDINATOR))).contains(&format!("Session inconnue « {COORDINATOR} »")));
    assert!(err(f.client.budget_pool(TaskCall::new("pool"))).contains("identifiant de tâche invalide : \"pool\""));
    f.start("auto", COORDINATOR).unwrap();
    f.settle();
    let used = b(f.client.budget_pool(TaskCall::new(COORDINATOR))).unwrap();
    assert_eq!((used.tokens, used.usd, used.tokens_complete, used.usd_complete), (None, None, true, false));
    assert!(used.known_tokens > 0);
    assert!(f.updates().iter().any(|u| matches!(u, Update::PoolChanged { task_id, .. } if task_id == COORDINATOR)));
    let set = |tokens: serde_json::Value, usd: serde_json::Value, shared: bool| {
        f.call("harness_budget_set", json!({ "taskId": COORDINATOR, "tokens": tokens, "usd": usd, "shared": shared }))
            .and_then(|v| serde_json::from_value::<PoolView>(v).map_err(|e| e.to_string()))
    };
    assert!(set(json!(1000), json!(null), false).unwrap_err().contains("Choisis le budget partagé du coordinateur"));
    assert!(set(json!(0), json!(null), true).unwrap_err().contains("budget en jetons : un entier positif"));
    assert!(set(json!(null), json!(-1), true).unwrap_err().contains("budget en dollars : un montant positif"));
    assert!(set(json!(9007199254740992u64), json!(null), true).unwrap_err().contains("Le plafond de jetons est trop élevé"));
    assert!(set(json!(1.5), json!(null), true).unwrap_err().contains("paramètres invalides : invalid type: floating point `1.5`, expected u64"));
    assert!(f
        .call("harness_budget_set", json!({ "taskId": COORDINATOR, "tokens": 1, "usd": null, "shared": true, "worker": true }))
        .unwrap_err()
        .contains("unknown field `worker`"));
    // Un plafond sous la consommation : le tour suivant est refusé, la consommation reste.
    let ceiling = set(json!(used.known_tokens), json!(null), true).unwrap();
    assert_eq!((ceiling.tokens, ceiling.known_tokens), (Some(used.known_tokens), used.known_tokens));
    f.send(COORDINATOR, "Corrige le filtre des sessions fermées.").unwrap();
    f.settle();
    let failed: Vec<String> = f.blocks().iter().filter_map(|b| if let Block::Notice { kind, text } = b { (kind == "turn.failed").then(|| text.clone()) } else { None }).collect();
    assert_eq!(
        failed.last().unwrap(),
        &format!("budget épuisé : Shared budget: {} jetons utilisés pour un budget de {}", used.known_tokens, used.known_tokens)
    );
    assert_eq!(f.mock.snapshot().tasks[0].state, TaskState::Idle);
    // Un plafond en dollars avec un coût inconnu : refusé aussi ; lever les plafonds rouvre les tours.
    set(json!(null), json!(5), true).unwrap();
    f.send(COORDINATOR, "Corrige le filtre des sessions fermées.").unwrap();
    f.settle();
    let last = f.blocks().into_iter().rev().find(|b| kind(b) == "notice").unwrap();
    assert_eq!(last, Block::Notice { kind: "turn.failed".into(), text: "budget épuisé : Budget partagé : coût incomplet".into() });
    let lifted = set(json!(null), json!(null), true).unwrap();
    assert_eq!((lifted.tokens, lifted.usd, lifted.known_tokens), (None, None, used.known_tokens));
    f.send(COORDINATOR, "Corrige le filtre des sessions fermées.").unwrap();
    f.settle();
    assert!(b(f.client.budget_pool(TaskCall::new(COORDINATOR))).unwrap().known_tokens > used.known_tokens);
}

// « confiance : décisions de la machine, la plus récente d'abord, avec ce que le projet déclare maintenant »
#[test]
fn confiance_decisions_de_la_machine() {
    let f = Fixture::new(MockOptions { instant: true, live: false, seed: Some(7), ..MockOptions::default() });
    let listed = b(f.client.trusted_projects()).unwrap();
    assert_eq!(
        listed.iter().map(|p| (p.project.as_str(), p.state, p.present)).collect::<Vec<_>>(),
        [("C:\\Projets\\atelier-api", TrustState::Trusted, true), ("C:\\Projets\\inser", TrustState::Changed, true), ("C:\\Projets\\ancien-site", TrustState::Nothing, false)]
    );
    let inser = &listed[1];
    assert_eq!(
        inser.declarations.iter().map(|d| (d.kind, d.name.as_str())).collect::<Vec<_>>(),
        [(DeclarationKind::Mcp, "playwright"), (DeclarationKind::Mcp, "sentry"), (DeclarationKind::Agent, "relecteur")]
    );
    assert_eq!(inser.trusted.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["playwright", "relecteur"]);
    assert_eq!(inser.skipped, vec![SkippedDeclaration { source: ".claude/skills/ancien".into(), reason: "lien, non suivi".into() }]);
    assert_eq!(inser.declarations[1].detail, "https://mcp.sentry.dev/sse?token=***");
    assert!(inser.declarations.iter().all(|d| d.sha256.len() == 64 && d.sha256.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())));
    assert!(listed[2].decided_at_ms < listed[0].decided_at_ms);
}

fn trust(f: &Fixture, folder: &str) -> Result<ProjectTrust, String> {
    b(f.client.project_trust(ProjectTrustCall { folder: folder.into() }))
}

// « confiance : lire un dossier, approuver ce qui a été lu, refuser ce qui a changé ; même source que MCP »
#[test]
fn confiance_lire_approuver_refuser() {
    let f = Fixture::new(MockOptions { instant: true, live: false, seed: Some(7), ..MockOptions::default() });
    assert!(trust(&f, "Projets/x").unwrap_err().contains("le dossier doit être un chemin absolu : Projets/x"));
    assert!(trust(&f, "C:\\Projets\\ancien-site").unwrap_err().contains("introuvable"));
    let empty = trust(&f, "D:\\vide").unwrap();
    assert_eq!((empty.project.as_str(), empty.state, empty.declarations.len(), empty.decided_at_ms), ("D:\\vide", TrustState::Nothing, 0, None));
    let read = trust(&f, "C:/Projets/termorcharness/host").unwrap();
    assert_eq!((read.project.as_str(), read.state, read.trusted.len()), ("C:\\Projets\\termorcharness", TrustState::Undecided, 0));
    let approve = |folder: &str, digests: Vec<String>| b(f.client.trust_project(TrustProjectCall { folder: folder.into(), digests }));
    assert!(approve("C:/Projets/termorcharness", vec!["nope".into()]).unwrap_err().contains("empreintes de déclarations invalides"));
    assert!(approve("C:/Projets/termorcharness", vec!["0".repeat(64)])
        .unwrap_err()
        .contains("confiance du projet : les déclarations du projet ont changé depuis leur lecture : relis-les avant de décider"));
    let trusted = approve("C:/Projets/termorcharness", read.declarations.iter().map(|d| d.sha256.clone()).collect()).unwrap();
    assert_eq!(trusted.state, TrustState::Trusted);
    assert_eq!(b(f.client.trusted_projects()).unwrap()[0].project, "C:\\Projets\\termorcharness");
    // inser : approuver ce qui est lu maintenant passe le projet à « trusted », aussi pour la page MCP.
    let inser = trust(&f, "C:\\Projets\\inser").unwrap();
    approve("C:\\Projets\\inser", inser.declarations.iter().map(|d| d.sha256.clone()).collect()).unwrap();
    let mcp = b(f.client.mcp_servers(McpServersCall { folders: Some(vec!["C:/Projets/inser".into()]) })).unwrap();
    assert_eq!((mcp.projects[0].project.as_str(), mcp.projects[0].state), ("C:\\Projets\\inser", TrustState::Trusted));
    assert!(mcp.projects[0].servers.iter().all(|s| s.trusted));
}

// « confiance : la retirer arrête et ferme les sessions du projet ; un chemin relatif est refusé »
#[test]
fn confiance_la_retirer_ferme_les_sessions() {
    let f = Fixture::new(MockOptions { instant: true, live: false, seed: Some(7), ..MockOptions::default() });
    f.subscribe();
    let distrust = |p: &str| b(f.client.distrust_project(DistrustProjectCall { project: p.into() }));
    assert!(distrust("a").unwrap_err().contains("chemin de projet invalide : \"a\""));
    assert!(!distrust("C:\\Projets\\termorcharness").unwrap());
    assert!(distrust("C:\\Projets\\inser").unwrap());
    f.settle();
    let snapshot = f.mock.snapshot();
    assert!(snapshot.tasks.iter().filter(|t| t.repo == "C:/Projets/inser").all(|t| t.state == TaskState::Closed));
    assert!(snapshot.cards.is_empty());
    assert_eq!(snapshot.tasks.iter().find(|t| t.repo == "C:/Projets/termorcharness").unwrap().state, TaskState::Idle);
    assert!(!b(f.client.trusted_projects()).unwrap().iter().any(|p| p.project == "C:\\Projets\\inser"));
    assert_eq!(b(f.client.mcp_servers(McpServersCall { folders: Some(vec!["C:/Projets/inser".into()]) })).unwrap().projects[0].state, TrustState::Undecided);
    assert!(!distrust("C:\\Projets\\inser").unwrap());
}

fn modules() -> Option<std::collections::BTreeMap<String, bool>> {
    flags(&[("quota.fallback", true), ("schedules", true), ("secrets.broker", true)])
}

// « modules : chacun refusé tant que son drapeau était coupé à l'ouverture, en le nommant ; le fichier seul n'y change rien »
#[test]
fn modules_refuses_tant_que_leur_drapeau_est_coupe() {
    let f = Fixture::new(MockOptions { instant: true, live: false, ..MockOptions::default() });
    assert_eq!(
        err(f.client.quota_fallbacks()),
        "relais de quota : fonction expérimentale coupée sur cette machine. Active le flag quota.fallback dans Réglages → Développement, puis relance le harness"
    );
    assert!(err(f.client.schedules()).contains("planifications : fonction expérimentale coupée sur cette machine. Active le flag schedules"));
    assert!(err(f.client.secret_identities()).contains("courtier de secrets : fonction expérimentale coupée sur cette machine. Active le flag secrets.broker"));
    assert!(err(f.client.set_secret_value(SecretValueSet { name: "gh".into(), value: "tok-12345678".into() })).contains("Active le flag secrets.broker"));
    // Allumé dans flags.json : appliqué au prochain démarrage seulement.
    set_flag(&f, "schedules", json!(true)).unwrap();
    assert!(err(f.client.schedules()).contains("Active le flag schedules"));
    // Les paramètres se lisent avant le drapeau.
    assert!(f.call("harness_quota_fallbacks_save", json!({ "fallbacks": {}, "extra": 1 })).unwrap_err().contains("paramètres invalides : unknown field `extra`, expected `fallbacks`"));
    let f = Fixture::new(MockOptions { instant: true, live: false, flags_env: Some("schedules=on".into()), ..MockOptions::default() });
    assert_eq!(b(f.client.schedules()).unwrap().state, ModuleFileState::Ready);
}

fn save_fallbacks(f: &Fixture, fallbacks: serde_json::Value) -> Result<QuotaFallbacks, String> {
    f.call("harness_quota_fallbacks_save", json!({ "fallbacks": fallbacks })).and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
}

// « relais de quota : lu, remplacé en entier, refus du vrai harness ; un id inconnu n'est pas une erreur »
#[test]
fn relais_de_quota() {
    let f = Fixture::new(MockOptions { instant: true, live: false, flags_file: modules(), ..MockOptions::default() });
    let read = b(f.client.quota_fallbacks()).unwrap();
    assert_eq!(
        (read.state, read.reason.as_deref(), read.max_fallbacks, read.file.as_str()),
        (ModuleFileState::Ready, None, 8, "C:\\Users\\dev\\.termorcharness\\data\\engine-fallbacks.json")
    );
    assert_eq!(serde_json::to_value(&read.fallbacks).unwrap(), json!({ "claude": ["claude-client-atelier-7p2x9d", "codex"], "codex-openrouter": [] }));
    let saved = save_fallbacks(&f, json!({ "codex-cli": ["codex"], "claude": ["codex", "ailleurs"] })).unwrap();
    assert_eq!(saved.fallbacks.keys().cloned().collect::<Vec<_>>(), ["claude", "codex-cli"]);
    assert_eq!(saved.fallbacks["claude"], vec!["codex", "ailleurs"]);
    assert!(save_fallbacks(&f, json!({ "claude": ["claude"] })).unwrap_err().contains("claude ne peut pas se secourir lui-même"));
    assert!(save_fallbacks(&f, json!({ "claude": ["codex", "codex"] })).unwrap_err().contains("claude liste codex deux fois"));
    assert!(save_fallbacks(&f, json!({ "Claude": [] })).unwrap_err().contains("identifiant d’instance invalide : \"Claude\""));
    let nine: Vec<String> = (0..9).map(|i| format!("codex-{i}")).collect();
    assert!(save_fallbacks(&f, json!({ "claude": nine })).unwrap_err().contains("claude : au plus 8 instances de secours, pas 9"));
    // Refusé en entier : le fichier n'a pas changé.
    assert_eq!(b(f.client.quota_fallbacks()).unwrap().fallbacks, saved.fallbacks);
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, flags_file: modules(), ..MockOptions::default() });
    let absent = b(f.client.quota_fallbacks()).unwrap();
    assert_eq!((absent.state, absent.fallbacks.len()), (ModuleFileState::Absent, 0));
}

fn save_schedules(f: &Fixture, schedules: serde_json::Value) -> Result<Schedules, String> {
    f.call("harness_schedules_save", json!({ "schedules": schedules })).and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
}

// « planifications : lues avec leurs exécutions ; une entrée enregistrée n'a pas d'exécution avant d'être vue »
#[test]
fn planifications_lues_avec_leurs_executions() {
    let f = Fixture::new(MockOptions { instant: true, live: false, flags_file: modules(), ..MockOptions::default() });
    let read = b(f.client.schedules()).unwrap();
    assert_eq!((read.state, read.max_schedules, read.min_every_minutes, read.max_every_minutes, read.max_failures), (ModuleFileState::Ready, 32, 15, 720, 3));
    assert_eq!(read.schedules.iter().map(|s| s.entry.id.as_str()).collect::<Vec<_>>(), ["revue-nocturne", "veille-dependances", "tests-instables", "point-hebdo"]);
    let run = read.schedules[0].run.clone().unwrap();
    assert_eq!((run.failures, run.disabled.as_deref(), run.last_task.as_deref()), (0, None, Some("desk-sched-revue-nocturne-1795743000")));
    assert!(read.schedules[2].run.as_ref().unwrap().disabled.as_ref().unwrap().contains("3 consecutive start failures"));
    // Un champ facultatif à null n'est pas écrit.
    assert!(serde_json::to_value(&read.schedules[1].entry).unwrap().get("instance").is_none());
    let entries: Vec<serde_json::Value> = read.schedules.iter().map(|s| serde_json::to_value(&s.entry).unwrap()).collect();
    let fresh_entry = json!({ "id": "doc-quotidienne", "enabled": true, "rule": { "times": ["08:00", "13:15"] }, "project": "C:\\Projets\\inser", "prompt": "Mets la doc à jour.", "engine": "claude", "instance": null, "mode": "ask" });
    let mut all = entries.clone();
    all.push(fresh_entry);
    let saved = save_schedules(&f, json!(all)).unwrap();
    assert_eq!(
        serde_json::to_value(&saved.schedules[4]).unwrap(),
        json!({ "entry": { "id": "doc-quotidienne", "enabled": true, "rule": { "times": ["08:00", "13:15"] }, "project": "C:\\Projets\\inser", "prompt": "Mets la doc à jour.", "engine": "claude", "mode": "ask" }, "run": null })
    );
    // Suspendre change l'entrée : son exécution repart de zéro, échecs oubliés, une fois vue.
    let suspended: Vec<serde_json::Value> = saved
        .schedules
        .iter()
        .map(|s| {
            let mut e = serde_json::to_value(&s.entry).unwrap();
            if s.entry.id == "tests-instables" {
                e["enabled"] = json!(false);
            }
            e
        })
        .collect();
    assert!(save_schedules(&f, json!(suspended)).unwrap().schedules[2].run.is_none());
    let seen = b(f.client.schedules()).unwrap();
    let r2 = seen.schedules[2].run.clone().unwrap();
    assert_eq!((r2.failures, r2.disabled.as_deref()), (0, None));
    let r4 = seen.schedules[4].run.clone().unwrap();
    assert_eq!((r4.last_slot_ms, r4.failures), (None, 0));
}

// « planifications : refus du vrai harness, dans son ordre ; une approuvée ne change que d'activation »
#[test]
fn planifications_refus_du_vrai_harness() {
    let f = Fixture::new(MockOptions { instant: true, live: false, flags_file: modules(), ..MockOptions::default() });
    let entries: Vec<ScheduleEntry> = b(f.client.schedules()).unwrap().schedules.into_iter().map(|s| s.entry).collect();
    let base = json!({ "id": "x", "enabled": true, "rule": { "times": ["02:30"] }, "project": "C:\\Projets\\inser", "prompt": "Revue", "engine": "codex", "mode": "auto" });
    let refuse = |k: &str, v: serde_json::Value| {
        let mut e = base.clone();
        e[k] = v;
        save_schedules(&f, json!([e])).unwrap_err()
    };
    assert!(refuse("mode", json!("full")).contains("x : le mode full n'est pas permis à une planification : plan, ask ou auto"));
    assert!(refuse("mode", json!("yolo")).contains("x : mode inconnu \"yolo\" : plan, ask ou auto"));
    assert!(refuse("id", json!("Nightly")).contains("Nightly : identifiant invalide (a-z, 0-9, -, 40 caractères au plus, une lettre d'abord)"));
    assert!(refuse("project", json!("Projets/inser")).contains("x : chemin de projet invalide : \"Projets/inser\""));
    assert!(refuse("prompt", json!("  ")).contains("x : la consigne est vide"));
    assert!(refuse("engine", json!("gemini")).contains("x : moteur gemini non branché au harness (codex ou claude ou opencode)"));
    assert!(refuse("rule", json!({ "times": ["2:30"] })).contains("x : heure invalide \"2:30\" : HH:MM attendu"));
    assert!(refuse("rule", json!({ "times": ["24:00"] })).contains("x : heure invalide \"24:00\""));
    assert!(refuse("rule", json!({ "times": [] })).contains("x : de 1 à 24 heures dans rule.times"));
    assert!(refuse("rule", json!({ "everyMinutes": 10 })).contains("x : rule.everyMinutes va de 15 à 720 : pas 10"));
    assert!(refuse("rule", json!({ "times": ["02:30"], "everyMinutes": 60 })).contains("x : rule demande soit times, soit everyMinutes"));
    assert!(refuse("rule", json!({ "times": ["02:30"], "days": [] })).contains("x : rule.days est vide"));
    assert!(refuse("rule", json!({ "times": ["02:30"], "days": ["lun"] })).contains("x : jour inconnu \"lun\" : mon, tue, wed, thu, fri, sat, sun"));
    assert!(refuse("webhook", json!("https://example.com")).contains("paramètres invalides : unknown field `webhook`"));
    assert!(save_schedules(&f, json!([base, base])).unwrap_err().contains("x : identifiant en double"));
    let as_values = |list: Vec<ScheduleEntry>| json!(list);
    let mut changed = entries.clone();
    if let Some(e) = changed.iter_mut().find(|e| e.id == "point-hebdo") {
        e.prompt = "Autre chose".into();
    }
    assert!(save_schedules(&f, as_values(changed)).unwrap_err().contains("Une planification approuvée peut être activée, suspendue ou supprimée."));
    let mut paused = entries.clone();
    if let Some(e) = paused.iter_mut().find(|e| e.id == "point-hebdo") {
        e.enabled = false;
    }
    let saved = save_schedules(&f, as_values(paused)).unwrap();
    let hebdo = &saved.schedules[3].entry;
    assert_eq!((hebdo.id.as_str(), hebdo.enabled, hebdo.approval.as_ref().unwrap().coordinator.as_str()), ("point-hebdo", false, "desk-1795600000000-c0ffee"));
    let without: Vec<ScheduleEntry> = entries.into_iter().filter(|e| e.id != "point-hebdo").collect();
    assert_eq!(save_schedules(&f, as_values(without)).unwrap().schedules.len(), 3);
}

fn save_identities(f: &Fixture, identities: serde_json::Value) -> Result<SecretIdentities, String> {
    f.call("harness_secret_identities_save", json!({ "identities": identities })).and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
}

// « secrets : identités déclarées, hôtes et en-tête tels que le harness les écrit ; présence de la valeur seulement »
#[test]
fn secrets_identites_declarees() {
    let f = Fixture::new(MockOptions { instant: true, live: false, flags_file: modules(), ..MockOptions::default() });
    let read = b(f.client.secret_identities()).unwrap();
    assert_eq!((read.state, read.vault, read.file.as_str()), (ModuleFileState::Ready, Vault::File, "C:\\Users\\dev\\.termorcharness\\data\\secret-identities.json"));
    assert_eq!(read.identities.iter().map(|i| (i.entry.name.as_str(), i.stored)).collect::<Vec<_>>(), [("gh", true), ("corp-api", false)]);
    let mut list: Vec<serde_json::Value> = read.identities.iter().map(|i| serde_json::to_value(&i.entry).unwrap()).collect();
    list.push(json!({ "name": "meteo", "hosts": ["API.Meteo.example:443", "10.0.0.7:8080"], "header": "  X-Token:   Jeton {secret}" }));
    let saved = save_identities(&f, json!(list)).unwrap();
    assert_eq!(
        serde_json::to_value(&saved.identities[2]).unwrap(),
        json!({ "entry": { "name": "meteo", "hosts": ["api.meteo.example", "10.0.0.7:8080"], "header": "X-Token: Jeton {secret}" }, "stored": false, "vaultError": null })
    );
    let refuse = |k: &str, v: serde_json::Value| {
        let mut e = json!({ "name": "gh", "hosts": ["api.github.com"], "header": "Authorization: Bearer {secret}" });
        e[k] = v;
        save_identities(&f, json!([e])).unwrap_err()
    };
    assert!(refuse("name", json!("GH")).contains("secret-identities.json: identity \"GH\": identity name \"GH\": lowercase letters"));
    assert!(refuse("hosts", json!([])).contains("identity \"gh\": between 1 and 16 hosts"));
    assert!(refuse("hosts", json!(["https://api.github.com"])).contains("host \"https://api.github.com\": invalid port"));
    assert!(refuse("hosts", json!(["*.github.com"])).contains("host \"*.github.com\": a host name such as api.example.com"));
    assert!(refuse("hosts", json!(["api.github.com/v3"])).contains("no scheme, path or wildcard"));
    assert!(refuse("header", json!("Host: {secret}")).contains("this header is written by the HTTP client itself"));
    assert!(refuse("header", json!("Authorization: Bearer")).contains("the value must hold `{secret}` exactly once"));
    assert!(refuse("header", json!("Authorization Bearer {secret}")).contains("expected `Name: value with {secret}`"));
    let first = serde_json::to_value(&read.identities[0].entry).unwrap();
    assert!(save_identities(&f, json!([first, first])).unwrap_err().contains("identity \"gh\": declared twice"));
}

// « secrets : une valeur va au coffre, jamais rendue ni citée ; une identité retirée perd sa valeur »
#[test]
fn secrets_une_valeur_va_au_coffre() {
    let f = Fixture::new(MockOptions { instant: true, live: false, flags_file: modules(), ..MockOptions::default() });
    let value = "tok-0123456789abcdef";
    let set = |name: &str, v: &str| b(f.client.set_secret_value(SecretValueSet { name: name.into(), value: v.into() }));
    let stored = set("corp-api", value).unwrap();
    assert!(stored.identities[1].stored);
    assert!(!serde_json::to_string(&stored).unwrap().contains(value));
    let refused = |name: &str, v: &str| {
        let e = set(name, v).unwrap_err();
        assert!(!e.contains(v.trim()));
        e
    };
    assert_eq!(refused("nope", value), "identité nope non déclarée dans secret-identities.json (déclarées : gh, corp-api)");
    assert_eq!(refused("gh", "court-7"), "valeur de gh trop courte (8 caractères au moins) : elle ne pourrait pas être masquée");
    assert_eq!(refused("gh", " padded-value "), "valeur de gh : espaces au début ou à la fin, refusée plutôt que retouchée");
    assert_eq!(refused("gh", "two\nlines-value"), "secret secret-identity-gh : la valeur contient un caractère de contrôle (retour à la ligne ?)");
    let remove = |name: &str| b(f.client.remove_secret_value(SecretValueRemoveCall { name: name.into() }));
    assert!(!remove("corp-api").unwrap().identities[1].stored);
    assert_eq!(remove("retiree").unwrap().identities.len(), 2);
    assert!(remove("Bad Name").unwrap_err().contains("référence de secret invalide : \"secret-identity-Bad Name\""));
    // Retirer gh de la déclaration retire sa valeur ; la redéclarer ne la rend pas.
    let gh = serde_json::to_value(&b(f.client.secret_identities()).unwrap().identities[0].entry).unwrap();
    save_identities(&f, json!([{ "name": "corp-api", "hosts": ["api.corp.example:8443"], "header": "X-Api-Key: {secret}" }])).unwrap();
    let again = save_identities(&f, json!([gh])).unwrap();
    assert_eq!((again.identities[0].entry.name.as_str(), again.identities[0].stored), ("gh", false));
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, flags_file: modules(), ..MockOptions::default() });
    let absent = b(f.client.secret_identities()).unwrap();
    assert_eq!((absent.state, absent.identities.len()), (ModuleFileState::Absent, 0));
    assert!(err(f.client.set_secret_value(SecretValueSet { name: "gh".into(), value: value.into() }))
        .contains("no identity is declared on this machine: the user declares them in C:\\Users\\dev\\.termorcharness\\data\\secret-identities.json"));
}

fn journal(f: &Fixture, call: serde_json::Value) -> Result<Vec<crate::harness::client::JournalEvent>, String> {
    f.call("harness_journal", call).and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
}

// « checkpoints : un par tour fini, lus au journal (le plus récent d'abord) ; harness_fork_task part de l'un d'eux, fermée »
#[test]
fn checkpoints_un_par_tour_fini_et_fork() {
    let f = fresh(7);
    f.start("auto", ID).unwrap();
    f.settle();
    f.send(ID, "Encore une passe.").unwrap();
    f.settle();
    let events = journal(&f, json!({ "limit": 5, "kind": "checkpoint.created", "taskId": ID })).unwrap();
    assert_eq!(events.iter().map(|e| e.turn).collect::<Vec<_>>(), [Some(2), Some(1)]);
    assert_eq!((events[0].task_id.as_str(), events[0].kind.as_str()), (ID, "checkpoint.created"));
    assert!(events[0].payload["commit"].is_string());
    // Sans filtre de tâche, le journal simulé n'ajoute toujours aucune tâche.
    assert!(journal(&f, json!({ "limit": 5, "kind": "task.created" })).unwrap().is_empty());
    let fork = |checkpoint: &str, fork_id: &str| b(f.client.fork_task(ForkCall { task_id: ID.into(), checkpoint: checkpoint.into(), fork_id: fork_id.into() }));
    assert!(fork("7", "desk-1795942900000-f00001").unwrap_err().contains("le tour 7 n'a pas de checkpoint (tours qui en ont : 1, 2)"));
    let view = fork("1", "desk-1795942900000-f00002").unwrap();
    assert_eq!((view.task_id.as_str(), view.source.as_str(), view.turn, view.repo.as_str(), view.worktree), ("desk-1795942900000-f00002", ID, Some(1), "C:/Projets/inser", true));
    assert_eq!(f.mock.snapshot().tasks.iter().find(|t| t.task_id == view.task_id).unwrap().state, TaskState::Closed);
    // Sa conversation s'arrête au tour 1 de la source.
    let transcript = b(f.client.transcript(TaskCall::new(&view.task_id))).unwrap();
    assert!(transcript.iter().all(|e| e.turn.unwrap_or(1) <= 1));
    assert!(transcript.iter().any(|e| e.role == Role::User));
    assert!(fork("1", &view.task_id).unwrap_err().contains("existe déjà"));
}

// « harness_fork_task : refusé pendant un tour de la source »
#[test]
fn harness_fork_task_refuse_pendant_un_tour() {
    let f = fresh(7);
    f.start("ask", ID).unwrap();
    f.settle();
    assert!(err(f.client.fork_task(ForkCall { task_id: ID.into(), checkpoint: "base".into(), fork_id: "desk-1795942900000-f00003".into() })).contains("l’agent travaille encore"));
}

// « harness_delete : la tâche s'arrête (sa carte est refusée) puis disparaît ; redemander ne change rien »
#[test]
fn harness_delete_la_tache_s_arrete_puis_disparait() {
    let f = fresh(7);
    f.start("ask", ID).unwrap();
    f.settle();
    assert!(!f.cards().is_empty());
    b(f.client.delete(TaskCall::new(ID))).unwrap();
    assert!(f.updates().iter().any(|u| matches!(u, Update::CardClosed { .. })));
    assert!(f.mock.snapshot().tasks.is_empty());
    assert!(f.mock.snapshot().cards.is_empty());
    assert!(err(f.client.transcript(TaskCall::new(ID))).contains("inconnue"));
    b(f.client.delete(TaskCall::new(ID))).unwrap();
    assert!(err(f.client.delete(TaskCall::new("pas-une-tache"))).contains("invalide"));
}

const Q: i64 = 15 * 60_000;
const D: i64 = 86_400_000;
/// 30 jours UTC finis (1er au 31 octobre 2026).
const SINCE: i64 = 1790812800000;
const UNTIL: i64 = 1793404800000;

fn summary(f: &Fixture, since: i64, until: i64) -> Result<UsageSummary, String> {
    b(f.client.usage_summary(UsageSummaryCall { since_ms: since, until_ms: until }))
}

// « usage : déterministe, dans la plage, plusieurs fournisseurs, un modèle sans prix, du proportionnel, un jour vide »
#[test]
fn usage_deterministe_dans_la_plage() {
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, ..MockOptions::default() });
    let a = summary(&f, SINCE, UNTIL).unwrap();
    let z = summary(&f, SINCE, UNTIL).unwrap();
    assert_eq!(UsageSummary { read_at_ms: 0, ..a.clone() }, UsageSummary { read_at_ms: 0, ..z });
    assert_eq!((a.since_ms, a.until_ms), (SINCE, UNTIL));
    assert!(a.prices_as_of.len() == 10 && a.prices_as_of.as_bytes()[4] == b'-');
    for k in &a.buckets {
        assert_eq!(k.slot_start_ms % Q, 0);
        assert!(k.slot_start_ms >= SINCE && k.slot_start_ms < UNTIL);
        assert!(k.reports > 0);
    }
    let providers: std::collections::HashSet<Option<String>> = a.buckets.iter().map(|k| k.provider.clone()).collect();
    assert!(providers.len() >= 3);
    assert!(a.buckets.iter().any(|k| k.cost_usd.is_none()));
    assert!(a.buckets.iter().any(|k| k.cost_split == CostSplit::Proportional));
    assert!(a.buckets.iter().any(|k| k.model.is_none()));
    // Les fournisseurs du registre, jamais l'id du moteur : Codex répond `chatgpt`.
    let registry: Vec<String> = b(f.client.engines()).unwrap().into_iter().map(|e| e.provider).collect();
    assert!(providers.contains(&Some("chatgpt".into())));
    assert!(!providers.contains(&Some("codex".into())));
    for p in providers.iter().flatten() {
        assert!(registry.contains(p));
    }
    for p in &providers {
        assert!(a.providers.iter().find(|x| &x.provider == p).unwrap().tasks > 0);
    }
    // Au moins un jour UTC sans aucune tranche.
    let days: std::collections::HashSet<i64> = a.buckets.iter().map(|k| k.slot_start_ms / D).collect();
    assert!(days.len() < 30);
    // Une plage plus courte dit la même chose sur ce qu'elle couvre.
    let week = summary(&f, SINCE + 7 * D, SINCE + 14 * D).unwrap();
    let expected: Vec<UsageBucket> = a.buckets.iter().filter(|k| k.slot_start_ms >= week.since_ms && k.slot_start_ms < week.until_ms).cloned().collect();
    assert_eq!(week.buckets, expected);
}

// « usage : rien après maintenant »
#[test]
fn usage_rien_apres_maintenant() {
    let now = SINCE + 10 * D + 30 * 60_000;
    let s = usage_fixture(SINCE, UNTIL, now);
    assert!(s.buckets.iter().all(|k| k.slot_start_ms <= now));
    assert_eq!(s.read_at_ms, now);
}

// « usage : plages refusées comme par le harness »
#[test]
fn usage_plages_refusees() {
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, ..MockOptions::default() });
    assert!(summary(&f, UNTIL, SINCE).unwrap_err().contains("période d'usage vide"));
    assert!(summary(&f, SINCE, SINCE).unwrap_err().contains("période d'usage vide"));
    assert!(summary(&f, SINCE + 60_000, UNTIL).unwrap_err().contains("quart d'heure UTC"));
    assert!(summary(&f, SINCE, SINCE + 101 * D).unwrap_err().contains("100 jours au plus"));
    assert!(f.call("harness_usage_summary", json!({ "sinceMs": SINCE, "untilMs": UNTIL, "tz": "Europe/Paris" })).unwrap_err().contains("unknown field `tz`"));
    // 100 jours pile passent.
    assert!(summary(&f, SINCE, SINCE + 100 * D).is_ok());
}

// « usage : un harness plus ancien répond « méthode inconnue » (drapeau du mock) »
#[test]
fn usage_un_harness_plus_ancien() {
    assert_eq!(parse_unknown_methods(Some(" harness_usage_summary, n'importe quoi ,harness_stop")), vec!["harness_usage_summary", "harness_stop"]);
    assert!(parse_unknown_methods(None).is_empty());
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, unknown_methods: vec!["harness_usage_summary".into()], ..MockOptions::default() });
    assert!(summary(&f, SINCE, UNTIL).unwrap_err().contains("méthode inconnue : harness_usage_summary"));
}

// « clé d'idempotence : un doublon répond comme un succès, une autre demande est refusée, la preuve est au journal »
#[test]
fn cle_d_idempotence() {
    let f = fresh(7);
    f.start("auto", ID).unwrap();
    f.settle();
    let call = json!({ "taskId": ID, "consigne": "Encore une passe.", "attachments": [], "idempotencyKey": "msg-1" });
    // Pendant un tour : refusé, sans rien au journal.
    f.send(ID, "Un tour.").unwrap();
    assert!(f.call("harness_send", call.clone()).unwrap_err().contains("la tâche travaille déjà"));
    let queued = |f: &Fixture| journal(f, json!({ "limit": 50, "kind": "turn.queued_by_user", "taskId": ID })).unwrap();
    assert!(queued(&f).is_empty());
    f.settle();
    f.call("harness_send", call.clone()).unwrap();
    f.settle();
    let running = |f: &Fixture| f.states().iter().filter(|s| **s == TaskState::Running).count();
    let turns = running(&f);
    // Le même envoi, répété : aucun tour de plus.
    f.call("harness_send", call.clone()).unwrap();
    f.settle();
    assert_eq!(running(&f), turns);
    let mut other = call.clone();
    other["consigne"] = json!("Autre chose.");
    assert!(f.call("harness_send", other).unwrap_err().contains("la clé d’idempotence a déjà servi pour une autre demande"));
    let mut empty = call.clone();
    empty["idempotencyKey"] = json!("");
    assert!(f.call("harness_send", empty).unwrap_err().contains("clé d’idempotence invalide"));
    let events = queued(&f);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].payload["idempotencyKeyDigest"], json!(crate::harness::mock::util::sha256_hex(b"msg-1")));
    assert_eq!(events[0].payload["consigne"], json!("Encore une passe."));
    // Une tâche fermée : harness_resume, même règle.
    b(f.client.close(TaskCall::new(ID))).unwrap();
    let resume = json!({ "taskId": ID, "engine": "claude", "consigne": "On reprend.", "attachments": [], "idempotencyKey": "msg-2" });
    f.call("harness_resume", resume.clone()).unwrap();
    f.settle();
    f.call("harness_resume", resume).unwrap();
    assert_eq!(queued(&f).len(), 2);
}

// « pièces jointes : limites du harness, chemins écrits après la consigne »
#[test]
fn pieces_jointes_limites_et_chemins() {
    let f = fresh(7);
    f.start("auto", ID).unwrap();
    f.settle();
    let file = |name: &str| json!({ "name": name, "content": "data:text/plain;base64,aGVsbG8=" });
    let many: Vec<serde_json::Value> = (0..21).map(|i| file(&format!("{i}.txt"))).collect();
    assert!(f.call("harness_send", json!({ "taskId": ID, "consigne": "x", "attachments": many })).unwrap_err().contains("20 pièces jointes au plus"));
    assert!(f
        .call("harness_send", json!({ "taskId": ID, "consigne": "x", "attachments": [{ "name": "a.txt", "content": "pas une url" }] }))
        .unwrap_err()
        .contains("pièce jointe illisible : a.txt"));
    f.call("harness_send", json!({ "taskId": ID, "consigne": "Lis-les.", "attachments": [file("notes.txt"), file("notes.txt")] })).unwrap();
    f.settle();
    let prompt = texts(&f.blocks()).into_iter().find(|t| t.starts_with("Lis-les.")).unwrap();
    let re = regex::Regex::new(r"^Lis-les\.\n\nFiles attached by the user, in the task folder:\n- \.orcharness-attachments/[^/]+/notes\.txt\n- \.orcharness-attachments/[^/]+/2-notes\.txt$").unwrap();
    assert!(re.is_match(&prompt), "{prompt}");
}

// « harness_folder_kind : un dépôt simulé en worktree, sinon le dossier et sa raison (lot 3, AC-3.6) »
#[test]
fn harness_folder_kind() {
    let f = fresh(7);
    let kind = |p: &str| serde_json::to_value(b(f.client.folder_kind(p.into())).unwrap()).unwrap();
    assert_eq!(kind("C:/Projets/inser/"), json!({ "kind": "worktree", "branch": "main", "workerWorktree": true }));
    assert_eq!(kind("D:/notes"), json!({ "kind": "folder", "branch": null, "reason": "no-repository" }));
    assert_eq!(kind("C:/termorcharness/sessions/desk-1-a"), json!({ "kind": "folder", "branch": null, "reason": "in-place" }));
    // Un dossier disparu est une réponse, pas une erreur.
    assert_eq!(kind("D:/absent/projet"), json!({ "kind": "folder", "branch": null, "reason": "missing" }));
}

// « harness_journal avec kinds : les relevés du contexte de la tâche, un par tour fini, le plus récent d'abord (lot 3, AC-3.6) »
#[test]
fn harness_journal_avec_kinds() {
    let f = fresh(7);
    f.start("auto", ID).unwrap();
    // Avant la fin du premier tour : rien.
    assert!(journal(&f, json!({ "limit": 10, "taskId": ID, "kinds": ["engine.claude.context"] })).unwrap().is_empty());
    f.settle();
    f.send(ID, "Encore une passe.").unwrap();
    f.settle();
    let events = journal(&f, json!({ "limit": 10, "taskId": ID, "kinds": ["engine.claude.context", "engine.claude.request"] })).unwrap();
    assert_eq!(events.iter().map(|e| (e.kind.as_str(), e.turn)).collect::<Vec<_>>(), [("engine.claude.context", Some(2)), ("engine.claude.context", Some(1))]);
    assert_eq!(events[0].payload["maxTokens"], json!(200_000));
    assert!(journal(&f, json!({ "limit": 10, "taskId": ID, "kinds": ["engine.codex.usage"] })).unwrap().is_empty());
    assert!(journal(&f, json!({ "limit": 10, "taskId": ID, "kinds": [] })).unwrap_err().contains("de 1 à 16 types"));
}

// « harness_kernels et harness_status (lot 5, Développement) : noyaux des tâches ouvertes, isolation de la machine »
#[test]
fn harness_kernels_et_harness_status() {
    let f = fresh(7);
    assert!(b(f.client.kernels()).unwrap().is_empty());
    let view = f.start("auto", ID).unwrap();
    f.settle();
    assert_eq!(b(f.client.kernels()).unwrap(), vec![view.task_id.clone()]);
    b(f.client.close(TaskCall::new(&view.task_id))).unwrap();
    assert!(b(f.client.kernels()).unwrap().is_empty());
    let status = b(f.client.harness_status()).unwrap();
    assert_eq!((status.available, status.sandbox.as_deref(), status.engine_sandbox, status.engine_sandbox_source.as_deref()), (true, Some("appcontainer"), Some(true), Some("default")));
    let f = Fixture::new(MockOptions { instant: true, fixtures: false, unknown_methods: vec!["harness_kernels".into(), "harness_journal".into()], ..MockOptions::default() });
    assert!(err(f.client.kernels()).contains("méthode inconnue : harness_kernels"));
    assert!(journal(&f, json!({ "limit": 100 })).unwrap_err().contains("méthode inconnue : harness_journal"));
}

// Propre au portage Rust : l'abonnement, l'arrêt simulé, les remplacements et le journal des appels.
#[test]
fn abonnement_arret_simule_et_remplacements() {
    let f = fresh(7);
    f.mock.lose_harness();
    assert_eq!(*f.lost.lock(), 1);
    f.start("auto", ID).unwrap();
    f.settle();
    assert!(f.updates().is_empty(), "plus rien après l'arrêt");
    f.mock.set_down(Some(super::super::MockDown::Daemon));
    assert!(b(f.client.subscribe(Arc::new(|_| {}))).unwrap_err().contains("termorcharness stopped"));
    f.mock.set_down(None);
    assert_eq!(f.subscribe().tasks.len(), 1);
    f.mock.set_override("harness_kernels", Some(Arc::new(|_, _| Box::pin(async { Ok(json!(["x"])) }))));
    assert_eq!(b(f.client.kernels()).unwrap(), vec!["x"]);
    f.mock.set_override("harness_kernels", None);
    assert_eq!(f.mock.calls_to("harness_kernels").len(), 1);
    assert_eq!(f.mock.calls_to("harness_start").len(), 1);
}

// Propre au portage Rust : hors `instant`, le fil de fond joue les minuteries à leur échéance.
#[test]
fn hors_instant_le_fil_de_fond_joue_les_tours() {
    let f = Fixture::new(MockOptions { speed: 1000.0, fixtures: false, live: false, seed: Some(7), ..MockOptions::default() });
    f.subscribe();
    f.start("auto", ID).unwrap();
    f.settle();
    assert_eq!(f.states().last(), Some(&TaskState::Idle));
}

/// La mémoire simulée suit les règles du Kernel qui se voient : accord sur une version, taille,
/// secret, rejeu, et rien n'entre tant que le drapeau est éteint. Allumée sans réglage.
#[test]
fn memoire_simulee() {
    use crate::harness::memory::*;
    let off = Fixture::new(MockOptions { instant: true, fixtures: false, flags_file: Some(flags_map(&[("memory.notes", false)])), ..MockOptions::default() });
    let ask = |text: &str, key: &str| MemoryAdd { key: key.into(), scope: MemoryScopeName::User, folder: None, text: text.into() };
    assert!(b(off.client.add_memory(ask("Un fait.", "cle-0001"))).unwrap_err().starts_with("memory_off"));
    let f = fresh(7);
    let note = b(f.client.add_memory(ask("Un fait.", "cle-0001"))).unwrap();
    assert_eq!(b(f.client.add_memory(ask("Un fait.", "cle-0001"))).unwrap().id, note.id, "rejeu");
    assert!(b(f.client.add_memory(ask("jeton ghp_abc", "cle-0002"))).unwrap_err().starts_with("memory_secret"));
    let decide = |version, text: Option<&str>| MemoryDecide { id: note.id.clone(), version, decision: MemoryDecision::Confirm, text: text.map(str::to_string), scope: None, folder: None };
    let kept = b(f.client.decide_memory(decide(1, Some("Un fait corrigé.")))).unwrap().note.unwrap();
    assert_eq!((kept.version, kept.text.as_str()), (2, "Un fait corrigé."));
    assert!(b(f.client.decide_memory(decide(1, None))).unwrap_err().starts_with("memory_version"));
    for n in 0..2 {
        b(f.client.add_memory(ask(&"x".repeat(1000), &format!("cle-long-{n}")))).unwrap();
    }
    let view = b(f.client.memory(MemoryQuery::default())).unwrap();
    assert!(view.enabled && view.scopes[0].used <= view.scopes[0].limit);
    assert!(b(f.client.add_memory(ask(&"x".repeat(1000), "cle-pleine"))).unwrap_err().starts_with("memory_full"));
    assert_eq!(b(f.client.forget_memory(MemoryForget { ids: vec![note.id.clone()] })).unwrap().forgotten, 1);
    assert_eq!(b(f.client.forget_memory(MemoryForget { ids: vec![note.id] })).unwrap().forgotten, 0);
}
