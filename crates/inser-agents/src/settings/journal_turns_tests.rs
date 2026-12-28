use super::*;
use inser_core::i18n::{Language, with_language};
use serde_json::{Value, json};

const A: &str = "desk-1795940000000-aaaaaa";
const B: &str = "desk-1795940000000-bbbbbb";

fn ev(seq: i64, task: &str, turn: Option<i64>, kind: &str, payload: Value) -> JournalEvent {
    JournalEvent { seq, ts_ms: 1_000_000 + seq * 1_000, task_id: task.into(), turn, kind: kind.into(), payload: payload.as_object().cloned().unwrap_or_default() }
}

/// Une charge coupée par le noyau : `{ "truncated": <les 4 096 premiers caractères du JSON> }`.
fn cut(payload: Value, chars: usize) -> Value {
    json!({ "truncated": payload.to_string().chars().take(chars).collect::<String>() })
}

/// Le journal tel que le harness le rend : du plus récent au plus ancien.
fn newest_first(mut events: Vec<JournalEvent>) -> Vec<JournalEvent> {
    events.sort_by_key(|e| std::cmp::Reverse(e.seq));
    events
}

fn no_day(_: i64) -> Option<NaiveDate> {
    None
}

fn idle(_: &str) -> bool {
    false
}

fn items(events: &[JournalEvent], view: JournalView, headers: bool, complete: bool) -> Vec<JournalItem> {
    journal_items(events, view, &Grouping { headers, complete, day_of: &no_day, working: &idle })
}

fn items_working(events: &[JournalEvent], view: JournalView, working: &dyn Fn(&str) -> bool) -> Vec<JournalItem> {
    journal_items(events, view, &Grouping { headers: false, complete: true, day_of: &no_day, working })
}

fn turns(list: &[JournalItem]) -> Vec<&Turn> {
    list.iter().filter_map(|i| if let JournalItem::Turn(t) = i { Some(t) } else { None }).collect()
}

fn find<'a>(list: &'a [JournalItem], task: &str, n: i64) -> &'a Turn {
    turns(list).into_iter().find(|t| t.task_id == task && t.turn == n).expect("tour")
}

/// Les lignes, lisibles : « turn N » pour un tour, le type pour un événement.
fn rows(list: &[JournalItem], events: &[JournalEvent]) -> Vec<String> {
    list.iter()
        .map(|i| match i {
            JournalItem::Event(e) => events[*e].kind.clone(),
            JournalItem::Turn(t) => format!("turn {}", t.turn),
            JournalItem::Header { .. } => "header".into(),
        })
        .collect()
}

fn step_kinds(t: &Turn) -> Vec<Step> {
    t.steps.iter().map(|(s, _)| *s).collect()
}

/// Un tour complet de recette : 11 événements, dont 3 étapes utiles.
fn full_turn(task: &str, turn: i64, from: i64) -> Vec<JournalEvent> {
    let t = Some(turn);
    vec![
        ev(from, task, t, "turn.started", json!({"consigne": "\n  Corrige le test\nensuite"})),
        ev(from + 1, task, t, "turn.prompt_accepted", json!({})),
        ev(from + 2, task, t, "engine.codex.tools", json!({"version": "0.164.0"})),
        ev(from + 3, task, t, "tool.requested", json!({"toolId": "c1", "name": "run_code", "input": {"code": "ls"}})),
        ev(from + 4, task, t, "permission.decided", json!({"by": "policy", "decision": {"decision": "allow"}, "key": "tool:run_code"})),
        ev(from + 5, task, t, "kernel.exec", json!({"toolId": "c1", "code": "ls"})),
        ev(from + 6, task, t, "kernel.result", json!({"toolId": "c1", "outcome": {"status": "ok"}})),
        ev(from + 7, task, t, "engine.message", json!({"text": "Fait."})),
        ev(from + 8, task, t, "kernel.snapshot", json!({})),
        ev(from + 9, task, t, "checkpoint.created", json!({"commit": "95d2d976aa", "changes": []})),
        ev(from + 10, task, t, "turn.finished", json!({"executed": 1, "denied": 0, "checkpoint": "95d2d976aa"})),
    ]
}

// Point 1 (A01) · un tour, une ligne : consigne, état, durée ; ses étapes utiles d'un côté, le
// reste compté de l'autre ; rien n'est perdu.
#[test]
fn un_tour_une_ligne() {
    let events = newest_first(full_turn(A, 1, 10));
    let list = items(&events, JournalView::Turns, false, true);
    assert_eq!(list.len(), 1, "{list:?}");
    let t = turns(&list)[0];
    assert_eq!((t.state, t.head, t.turn), (TurnState::Finished, Head::Read, 1));
    assert_eq!(t.prompt, Some(Excerpt { text: "Corrige le test".into(), truncated: false }));
    assert_eq!(t.ts_ms, 1_010_000);
    assert_eq!(t.duration_ms, Some(10_000));
    assert_eq!(turn_duration(t).as_deref(), Some("10 s"));
    assert_eq!(t.refusals, Some(0));
    assert!(!t.is_problem());
    assert_eq!(step_kinds(t), [Step::Tool, Step::Reply, Step::Checkpoint]);
    assert_eq!(t.technical.len(), 8);
    assert_eq!(t.len(), events.len());
    // Du plus ancien au plus récent, dans le tour.
    assert!(t.technical.windows(2).all(|w| events[w[0]].seq < events[w[1]].seq));
    assert_eq!(t.key, format!("{A}#1"));
}

// Point 1 (A01) · le motif d'un échec se lit sur la ligne.
#[test]
fn echec_et_motif() {
    let t1 = Some(1);
    let events = newest_first(vec![
        ev(1, A, t1, "turn.started", json!({"consigne": "Lance"})),
        ev(2, A, t1, "tool.requested", json!({"name": "run_code"})),
        ev(5, A, t1, "turn.failed", json!({"error": "engine crashed\u{202E}"})),
    ]);
    let list = items(&events, JournalView::Turns, false, true);
    let t = turns(&list)[0];
    assert_eq!(t.state, TurnState::Failed);
    assert_eq!(t.error, Some(Excerpt { text: "engine crashed\u{202E}".into(), truncated: false }));
    assert_eq!(error_text(t).as_deref(), Some("engine crashed\\u{202E}"), "échappé comme dans le fil (US90)");
    assert_eq!(t.duration_ms, Some(4_000));
    assert!(t.is_problem());
    assert_eq!(t.steps.last().map(|(s, _)| *s), Some(Step::Failed));
    // Sans motif dans une charge entière : il est dit qu'il manque.
    let bare = newest_first(vec![ev(1, A, t1, "turn.started", json!({})), ev(2, A, t1, "turn.failed", json!({}))]);
    let list = items(&bare, JournalView::Turns, false, true);
    assert_eq!(error_text(turns(&list)[0]).as_deref(), Some("No reason given"));
    assert_eq!(prompt_text(turns(&list)[0], false), "(no text)");
}

// Point 1 · un tour n'est « en cours » que si sa session travaille (`AgentsStore.tasks`) ;
// sinon, sans fin écrite, son état est neutre et ce n'est pas un problème.
#[test]
fn en_cours_seulement_si_la_session_travaille() {
    let events = newest_first(vec![
        ev(1, A, Some(1), "turn.started", json!({"consigne": "Un"})),
        ev(2, A, Some(1), "tool.requested", json!({"name": "run_code"})),
        ev(3, A, Some(2), "turn.started", json!({"consigne": "Deux"})),
        ev(4, B, Some(1), "turn.started", json!({"consigne": "Autre session"})),
    ]);
    let list = items(&events, JournalView::Turns, false, true);
    for (task, n) in [(A, 1), (A, 2), (B, 1)] {
        let t = find(&list, task, n);
        assert_eq!(t.state, TurnState::NoEnd, "{task} {n} : aucune session ne travaille");
        assert!(!t.is_problem(), "{task} {n} : pas un problème");
        assert_eq!(t.duration_ms, None);
    }
    assert!(items(&events, JournalView::Problems, false, true).is_empty());
    // A travaille : son dernier tour seulement est en cours ; l'autre session ne change pas.
    let a_works = |task: &str| task == A;
    let list = items_working(&events, JournalView::Turns, &a_works);
    assert_eq!(find(&list, A, 2).state, TurnState::Running);
    assert_eq!(find(&list, A, 1).state, TurnState::NoEnd, "un tour plus récent a commencé");
    assert_eq!(find(&list, B, 1).state, TurnState::NoEnd);
    // Une session qui travaille et dont le dernier tour a sa fin : rien n'est en cours.
    let mut done = full_turn(A, 1, 0);
    done.push(ev(20, A, None, "task.reopened", json!({})));
    let done = newest_first(done);
    assert_eq!(turns(&items_working(&done, JournalView::Turns, &a_works))[0].state, TurnState::Finished);
    // Début non lu, sans fin, session au travail : en cours ; sinon l'état n'est pas lu.
    let cut = newest_first(full_turn(A, 4, 100)[3..8].to_vec());
    assert_eq!(turns(&journal_items(&cut, JournalView::Turns, &Grouping { headers: false, complete: false, day_of: &no_day, working: &a_works }))[0].state, TurnState::Running);
    assert_eq!(turns(&items(&cut, JournalView::Turns, false, false))[0].state, TurnState::Unknown);
}

// Point 1 · l'arrêt voulu (`turn.failed`, `reason: interrupted`, le Stop du noyau) est
// « arrêté » : ni échec ni problème, sans motif d'échec ; sa durée se lit.
#[test]
fn arret_voulu() {
    let t1 = Some(1);
    let events = newest_first(vec![
        ev(1, A, t1, "turn.started", json!({"consigne": "Long calcul"})),
        ev(2, A, t1, "tool.requested", json!({"toolId": "c1", "name": "run_code"})),
        ev(3, A, t1, "kernel.exec", json!({"toolId": "c1", "code": "sleep(60)"})),
        ev(9, A, t1, "turn.failed", json!({"error": "stopped by the user", "reason": "interrupted"})),
    ]);
    let list = items(&events, JournalView::Turns, false, true);
    let t = turns(&list)[0];
    assert_eq!(t.state, TurnState::Stopped);
    assert!(!t.is_problem());
    assert_eq!((error_text(t), t.error.clone()), (None, None));
    assert_eq!(turn_duration(t).as_deref(), Some("8 s"));
    assert_eq!(step_kinds(t), [Step::Tool, Step::Stopped]);
    assert!(items(&events, JournalView::Problems, false, true).is_empty());
    assert!(!problem_event(&events[0]));
    // Lu aussi dans une charge coupée.
    let long = json!({"error": "stopped by the user", "reason": "interrupted", "tail": "x".repeat(5000)});
    let cut_stop = ev(9, A, t1, "turn.failed", cut(long, 4096));
    assert!(stopped_by_user(&cut_stop));
    // Un autre motif reste un échec ; l'arrêt de l'app reste une interruption.
    assert!(!stopped_by_user(&ev(9, A, t1, "turn.failed", json!({"error": "budget", "reason": "budget"}))));
    assert_eq!(state_label(TurnState::Stopped), "Stopped");
    with_language(Language::French, || {
        assert_eq!(state_label(TurnState::Stopped), "Arrêté");
        assert_eq!(Step::Stopped.label(), "Arrêt");
        assert_eq!(state_label(TurnState::NoEnd), "Fin non écrite");
    });
    assert_eq!(state_label(TurnState::NoEnd), "No end recorded");
}

#[test]
fn duree_regle_journal_exige_les_deux_champs_du_meme_evenement() {
    use inser_core::harness::schedule::SCHEDULED_TIME_LIMIT_ERROR as LIMIT;
    let end = |payload| ev(61, A, Some(1), "turn.failed", payload);
    let events = newest_first(vec![
        ev(1, A, Some(1), "turn.started", json!({"consigne": "Rapport"})),
        end(json!({"error": LIMIT, "reason": "interrupted"})),
    ]);
    let list = items(&events, JournalView::Turns, false, true);
    let t = turns(&list)[0];
    assert_eq!(state_label(t.state), "Time limit reached");
    assert_eq!(turn_duration(t).as_deref(), Some("1 min 0 s"));
    assert_eq!(step_kinds(t), [Step::Stopped]);
    assert_eq!(error_text(t), None);
    assert!(t.is_problem() && problem_event(&events[0]));
    assert!(!stopped_by_user(&events[0]));
    assert_eq!(turns(&items(&events, JournalView::Problems, false, true)).len(), 1);
    assert_eq!(event_summary(&events[0]), "The rule's time limit was reached");
    with_language(Language::French, || {
        assert!(turn_name(t, "14:02:31", false).contains("Durée limite atteinte"));
        assert_eq!(event_summary(&events[0]), "Durée maximale de la règle atteinte");
    });
    for payload in [
        json!({"reason": "interrupted"}),
        json!({"reason": "interrupted", "error": "turn stopped before its end: stopped by the user"}),
        json!({"reason": "interrupted", "error": format!("{LIMIT} later")}),
        json!({"reason": "budget", "error": LIMIT}),
        json!({"error": LIMIT}),
        cut(json!({"error": LIMIT, "reason": "interrupted", "tail": "x".repeat(5000)}), 4096),
    ] {
        let rows = [end(payload)];
        let list = items(&rows, JournalView::Turns, false, false);
        let other = turns(&list)[0];
        assert_ne!(other.state, t.state);
        assert_ne!(event_summary(&rows[0]), event_summary(&events[0]));
    }
}

// Interrompu à la réouverture : l'état est lu, la durée (jusqu'à la relance) n'est pas dite.
#[test]
fn tour_interrompu() {
    let t1 = Some(1);
    let events = newest_first(vec![
        ev(1, A, t1, "turn.started", json!({"consigne": "Un"})),
        ev(2, A, None, "task.reopened", json!({})),
        ev(3, A, t1, "turn.interrupted", json!({"reason": "orcharness stopped before the turn ended"})),
    ]);
    let list = items(&events, JournalView::Turns, false, true);
    let t = turns(&list)[0];
    assert_eq!((t.state, t.duration_ms), (TurnState::Interrupted, None));
    assert!(t.is_problem());
    assert_eq!(step_kinds(t), [Step::Interrupted]);
}

// Point 2 · une décision refusée et le `tool.denied` du même appel comptent pour un, les deux
// restent visibles ; un refus de l'hôte pendant une cellule compte à part.
#[test]
fn refus_comptes_une_fois() {
    let t1 = Some(1);
    let events = newest_first(vec![
        ev(1, A, t1, "turn.started", json!({"consigne": "Écris"})),
        // c1 tourne ; l'hôte refuse un appel dedans : un refus, sans outil à qui répondre.
        ev(2, A, t1, "tool.requested", json!({"toolId": "c1", "name": "run_code"})),
        ev(3, A, t1, "kernel.exec", json!({"toolId": "c1", "code": "open('x','w')"})),
        ev(4, A, t1, "permission.decided", json!({"by": "policy", "decision": {"decision": "deny"}, "key": "host:fs.write"})),
        ev(5, A, t1, "kernel.result", json!({"toolId": "c1", "outcome": {"status": "ok"}})),
        // c2 attend ; tu refuses : la décision et le `tool.denied` sont un seul refus.
        ev(6, A, t1, "tool.requested", json!({"toolId": "c2", "name": "run_code"})),
        ev(7, A, t1, "permission.card", json!({"summary": "rm -rf"})),
        ev(8, A, t1, "permission.decided", json!({"by": "human", "decision": {"decision": "deny", "reason": "non"}})),
        ev(9, A, t1, "tool.denied", json!({"toolId": "c2", "reason": "non"})),
        // c3 : un refus sans décision lue.
        ev(10, A, t1, "tool.requested", json!({"toolId": "c3", "name": "run_code"})),
        ev(11, A, t1, "tool.denied", json!({"toolId": "c3", "reason": "politique"})),
        ev(12, A, t1, "permission.decided", json!({"by": "policy", "decision": {"decision": "allow"}})),
        ev(13, A, t1, "turn.finished", json!({"denied": 2})),
    ]);
    let list = items(&events, JournalView::Turns, false, true);
    let t = turns(&list)[0];
    assert_eq!(t.refusals, Some(3), "hôte + c2 (une fois) + c3");
    assert!(t.has_refusal && t.is_problem());
    assert_eq!(
        step_kinds(t),
        [Step::Tool, Step::Denied, Step::Tool, Step::Asked, Step::Denied, Step::Denied, Step::Tool, Step::Denied],
        "les deux événements du refus de c2 restent visibles"
    );
    assert_eq!(turn_meta(t), ["12 s", "3 refusals"]);
    // Seuls : une décision et son `tool.denied`, un.
    let pair = [
        ev(1, A, t1, "tool.requested", json!({"toolId": "c9"})),
        ev(2, A, t1, "permission.decided", json!({"by": "human", "decision": {"decision": "deny"}})),
        ev(3, A, t1, "tool.denied", json!({"toolId": "c9"})),
    ];
    assert_eq!(refusal_count(&pair), 1);
    // Un refus d'hôte sans lien, puis un outil refusé : deux.
    let apart = [
        ev(1, A, t1, "permission.decided", json!({"by": "policy", "decision": {"decision": "deny"}, "key": "host:net"})),
        ev(2, A, t1, "tool.requested", json!({"toolId": "c8"})),
        ev(3, A, t1, "tool.denied", json!({"toolId": "c8"})),
    ];
    assert_eq!(refusal_count(&apart), 2);
}

// JRN-A03 point 2 · une demande d'outil coupée par le harness perd son `toolId` : le lien vient
// de `permission.card` (`toolId`, `requestSeq`) ; sans lui, le refus et le `tool.denied` qui le
// suit dans le même tour, pour le même outil, comptent pour un. Les deux restent visibles.
#[test]
fn refus_d_une_demande_tronquee() {
    let t1 = Some(1);
    let big = json!({"input": {"code": "x".repeat(5_000)}, "name": "run_code", "toolId": "c1"});
    // Le lien par la carte.
    let linked = newest_first(vec![
        ev(1, A, t1, "turn.started", json!({"consigne": "Écris"})),
        ev(2, A, t1, "tool.requested", cut(big.clone(), 4_096)),
        ev(3, A, t1, "permission.card", json!({"id": "card-1", "name": "run_code", "summary": "rm", "toolId": "c1", "requestSeq": 2})),
        ev(4, A, t1, "permission.decided", json!({"cardId": "card-1", "by": "human", "decision": {"decision": "deny", "reason": "non"}})),
        ev(5, A, t1, "tool.denied", json!({"toolId": "c1", "reason": "non"})),
        ev(6, A, t1, "turn.finished", json!({})),
    ]);
    let list = items(&linked, JournalView::Turns, false, true);
    let t = turns(&list)[0];
    assert_eq!(t.refusals, Some(1), "la carte relie la décision à c1");
    assert_eq!(step_kinds(t), [Step::Tool, Step::Asked, Step::Denied, Step::Denied], "les deux événements restent visibles");
    // Carte coupée elle aussi : le refus et le `tool.denied` qui suit comptent pour un.
    let unlinked = [
        ev(2, A, t1, "tool.requested", cut(big.clone(), 4_096)),
        ev(3, A, t1, "permission.card", cut(json!({"id": "card-1", "input": {"path": "y".repeat(5_000)}, "name": "run_code", "toolId": "c1"}), 4_096)),
        ev(4, A, t1, "permission.decided", json!({"cardId": "card-1", "by": "human", "decision": {"decision": "deny"}})),
        ev(5, A, t1, "tool.denied", json!({"toolId": "c1"})),
    ];
    assert_eq!(refusal_count(&unlinked), 1);
    // Pas trop large : le `tool.denied` d'un autre outil demandé, connu, compte à part.
    let other = [
        ev(1, A, t1, "tool.requested", json!({"toolId": "c5", "name": "run_code"})),
        ev(2, A, t1, "tool.requested", cut(big, 4_096)),
        ev(3, A, t1, "permission.decided", json!({"by": "human", "decision": {"decision": "deny"}})),
        ev(4, A, t1, "tool.denied", json!({"toolId": "c5"})),
        ev(5, A, t1, "tool.denied", json!({"toolId": "c1"})),
    ];
    assert_eq!(refusal_count(&other), 2, "c5 à part ; la décision et le refus de la demande coupée, un");
    // Pas un autre outil nommé : un `tool.denied` d'un autre nom que la carte compte à part.
    let named = [
        ev(1, A, t1, "tool.requested", json!({"truncated": "{\"input\":"})),
        ev(2, A, t1, "permission.card", json!({"id": "card-2", "name": "run_code", "summary": "rm"})),
        ev(3, A, t1, "permission.decided", json!({"cardId": "card-2", "by": "human", "decision": {"decision": "deny"}})),
        ev(4, A, t1, "tool.denied", json!({"toolId": "e1", "name": "web_fetch", "source": "engine"})),
    ];
    assert_eq!(refusal_count(&named), 2);
}

// Point 3 · une charge coupée par le harness se dit coupée : la consigne lue jusqu'à la
// coupure, suivie de « (tronqué) » ; un motif emporté par la coupure n'est pas « non fourni ».
#[test]
fn charges_tronquees() {
    let t1 = Some(1);
    let long = format!("Refactor the parser\u{202E} {}", "x".repeat(5000));
    let started = ev(1, A, t1, "turn.started", cut(json!({"consigne": long, "repo": "/src"}), 4096));
    let failed = ev(2, A, t1, "turn.failed", cut(json!({"error": format!("boom {}", "y".repeat(5000))}), 4096));
    let events = newest_first(vec![started.clone(), failed]);
    let list = items(&events, JournalView::Turns, false, true);
    let t = turns(&list)[0];
    assert!(t.prompt.as_ref().is_some_and(|p| p.truncated && p.text.starts_with("Refactor the parser")));
    let shown = prompt_text(t, false);
    assert!(shown.starts_with("Refactor the parser\\u{202E} x") && shown.ends_with("x … (truncated)"), "{shown}");
    let reason = error_text(t).unwrap();
    assert!(reason.starts_with("boom y") && reason.ends_with(" … (truncated)"), "{reason}");
    // La première ligne entière avant la coupure n'est pas dite tronquée.
    let lines = ev(1, A, t1, "turn.started", cut(json!({"consigne": format!("Première ligne\n{}", "z".repeat(5000))}), 4096));
    assert_eq!(excerpt(&lines, "consigne", true), Excerpt { text: "Première ligne".into(), truncated: false });
    assert_eq!(event_summary(&lines), "Première ligne (payload truncated)");
    // Le champ hors de ce qui reste : dit tel quel, jamais « sans texte » ni « non fourni ».
    let lost = ev(1, A, t1, "turn.started", cut(json!({"a": "w".repeat(5000), "consigne": "Fin"}), 4096));
    let gone = ev(2, A, t1, "turn.failed", cut(json!({"a": "w".repeat(5000), "error": "e"}), 4096));
    let events = newest_first(vec![lost, gone]);
    let list = items(&events, JournalView::Turns, false, true);
    let t = turns(&list)[0];
    assert_eq!(prompt_text(t, false), "Prompt truncated by the harness");
    assert_eq!(error_text(t).as_deref(), Some("Reason truncated by the harness"));
    assert_eq!(event_summary(&ev(3, A, t1, "engine.codex.items", cut(json!({"x": "v".repeat(5000)}), 4096))), "Payload truncated by the harness");
    assert_eq!(event_summary(&started), format!("Refactor the parser\u{202E} {} … (truncated)", "x".repeat(4096 - 34)));
    with_language(Language::French, || {
        assert_eq!(prompt_text(t, false), "Consigne tronquée par le harness");
        assert_eq!(error_text(t).as_deref(), Some("Motif tronqué par le harness"));
        assert_eq!(event_summary(&ev(3, A, t1, "x.y", cut(json!({"x": "v".repeat(5000)}), 4096))), "Charge tronquée par le harness");
        assert_eq!(event_summary(&lines), "Première ligne (charge tronquée)");
        let list = items(&newest_first(vec![started.clone()]), JournalView::Turns, false, true);
        assert!(prompt_text(turns(&list)[0], false).ends_with("x … (tronqué)"));
    });
    // Une charge entière garde le résumé du fil.
    assert_eq!(event_summary(&ev(1, A, t1, "engine.message", json!({"text": "Fait."}))), "Fait.");
}

// Point 3 · la lecture d'un JSON coupé : échappements, coupure au milieu d'un échappement,
// paire de substitution, champ absent.
#[test]
fn lecture_d_un_json_coupe() {
    assert_eq!(cut_field(r#"{"a":"x\"y\\z\nq\u00e9\ud83d\ude00","b":1"#, "a"), Some(("x\"y\\z\nqé😀".into(), true)));
    assert_eq!(cut_field(r#"{"a":"abc\u00"#, "a"), Some(("abc".into(), false)));
    assert_eq!(cut_field(r#"{"a":"abc\"#, "a"), Some(("abc".into(), false)));
    assert_eq!(cut_field(r#"{"a":"abc\ud83d"#, "a"), Some(("abc".into(), false)));
    assert_eq!(cut_field(r#"{"a":"début"#, "a"), Some(("début".into(), false)));
    assert_eq!(cut_field(r#"{"b":"\"a\":\"faux\""}"#, "a"), None, "une clé citée dans une valeur n'est pas le champ");
    assert_eq!(cut_field(r#"{"b":"x""#, "a"), None);
}

// Point 3 · rien n'annonce un journal complet sans preuve : un début manquant n'est « absent »
// que si tout est lu ; sinon il est « pas encore lu », ou « en lecture » pendant une lecture.
#[test]
fn tour_coupe_par_la_page() {
    let all = full_turn(A, 4, 100);
    let cut = newest_first(all[5..].to_vec());
    let list = items(&cut, JournalView::Turns, false, false);
    let t = turns(&list)[0];
    assert_eq!((t.head, t.state), (Head::Unread, TurnState::Finished), "la fin lue dit l'état");
    assert_eq!((t.prompt.clone(), t.duration_ms, t.refusals), (None, None, None));
    assert_eq!(t.ts_ms, all[5].ts_ms, "l'heure du plus ancien événement lu");
    assert_eq!(prompt_text(t, false), "Start of turn not read yet");
    assert_eq!(prompt_text(t, true), "Reading the start of the turn…");
    with_language(Language::French, || assert_eq!(prompt_text(t, true), "Lecture du début du tour…"));
    // Ni début ni fin : l'état n'est pas lu.
    let middle = newest_first(all[3..7].to_vec());
    let list = items(&middle, JournalView::Turns, false, false);
    assert_eq!(turns(&list)[0].state, TurnState::Unknown);
    assert_eq!(state_label(TurnState::Unknown), "State not read");
    let list = items(&middle, JournalView::Turns, false, true);
    assert_eq!(turns(&list)[0].head, Head::Absent);
    assert_eq!(prompt_text(turns(&list)[0], true), "Start of turn missing from the log");
    // Un refus lu sans le début : il est dit, sans compte.
    let mut denied = all[5..].to_vec();
    denied.push(ev(107, A, Some(4), "tool.denied", json!({})));
    let denied = newest_first(denied);
    let list = items(&denied, JournalView::Turns, false, false);
    let t = turns(&list)[0];
    assert!(t.has_refusal && t.refusals.is_none());
    assert_eq!(turn_meta(t), ["refusals read, start of turn missing"]);
    assert_eq!(problems_empty(true), "No failures, interruptions or refusals in the events read. Load older entries to look further back.");
}

// Focus et ouverture : la clé d'un tour ne change ni quand une page plus ancienne apporte
// son début, ni quand des événements plus récents arrivent.
#[test]
fn cles_stables() {
    let all = full_turn(A, 4, 100);
    let key = |events: &[JournalEvent]| {
        let events = newest_first(events.to_vec());
        let list = items(&events, JournalView::Turns, false, false);
        turns(&list)[0].key.clone()
    };
    assert_eq!(key(&all[5..]), key(&all));
    assert_eq!(key(&all[..4]), key(&all));
    assert_eq!(event_key(&all[0]), format!("100:{A}:turn.started"));
}

// Point 6 · un numéro de tour réutilisé : une fin ferme le tour, même si le premier début
// manque ; la clé de chaque occurrence ne change pas quand une page plus ancienne arrive.
#[test]
fn numero_reutilise() {
    let t1 = Some(1);
    let old = [
        ev(1, A, t1, "turn.started", json!({"consigne": "Premier"})),
        ev(2, A, t1, "tool.requested", json!({"name": "run_code"})),
        ev(3, A, t1, "turn.failed", json!({"error": "x"})),
    ];
    let new = [
        ev(4, A, t1, "turn.started", json!({"consigne": "Encore"})),
        ev(5, A, t1, "engine.message", json!({"text": "ok"})),
        ev(6, A, t1, "turn.finished", json!({})),
    ];
    // Page coupée : le premier début n'est pas lu ; l'ancienne fin ne rejoint pas le nouveau tour.
    let page: Vec<JournalEvent> = newest_first(old[1..].iter().chain(&new).cloned().collect());
    let list = items(&page, JournalView::Turns, false, false);
    let found = turns(&list);
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!((found[0].state, found[0].head, found[0].len()), (TurnState::Finished, Head::Read, 3));
    assert_eq!((found[1].state, found[1].head, found[1].len()), (TurnState::Failed, Head::Unread, 2));
    let keys_cut: Vec<String> = found.iter().map(|t| t.key.clone()).collect();
    // Tout lu, puis une occurrence encore plus ancienne : les clés déjà vues restent.
    let full = newest_first(old.iter().chain(&new).cloned().collect());
    let list = items(&full, JournalView::Turns, false, true);
    assert_eq!(turns(&list).iter().map(|t| t.key.clone()).collect::<Vec<_>>(), keys_cut);
    let mut older = vec![ev(-3, A, t1, "turn.started", json!({"consigne": "Zéro"})), ev(-2, A, t1, "turn.finished", json!({}))];
    older.extend(full.iter().cloned());
    let older = newest_first(older);
    let list = items(&older, JournalView::Turns, false, true);
    let keys: Vec<String> = turns(&list).iter().map(|t| t.key.clone()).collect();
    assert_eq!(keys[..2], keys_cut[..]);
    assert_eq!(keys, [format!("{A}#1"), format!("{A}#1~1"), format!("{A}#1~2")]);
    // Recommencé sans fin entre deux : deux tours aussi.
    let again = newest_first(vec![
        ev(1, A, t1, "turn.started", json!({"consigne": "Un"})),
        ev(2, A, t1, "turn.started", json!({"consigne": "Un, encore"})),
        ev(3, A, t1, "turn.finished", json!({})),
    ]);
    let list = items(&again, JournalView::Turns, false, true);
    assert_eq!(turns(&list).iter().map(|t| t.state).collect::<Vec<_>>(), [TurnState::Finished, TurnState::NoEnd]);
}

// Point 2 (A01) · deux sessions entremêlées : chaque événement va à son tour ; un en-tête par
// suite de la même session.
#[test]
fn deux_sessions_entremelees() {
    let mut events = Vec::new();
    for (i, (a, b)) in full_turn(A, 1, 0).into_iter().zip(full_turn(B, 7, 0)).enumerate() {
        events.push(JournalEvent { seq: 2 * i as i64, ..a });
        events.push(JournalEvent { seq: 2 * i as i64 + 1, ..b });
    }
    let events = newest_first(events);
    let list = items(&events, JournalView::Turns, true, true);
    let found = turns(&list);
    assert_eq!(found.len(), 2);
    assert!(found.iter().all(|t| t.len() == 11 && t.state == TurnState::Finished && t.head == Head::Read));
    assert_eq!(found.iter().map(|t| t.task_id.as_str()).collect::<Vec<_>>(), [B, A]);
    assert!(matches!(&list[0], JournalItem::Header { task_id, .. } if task_id == B));
    assert!(matches!(&list[2], JournalItem::Header { task_id, .. } if task_id == A));
    assert_eq!(list.len(), 4);
    let mut seq = full_turn(A, 1, 0);
    seq.extend(full_turn(A, 2, 20));
    let seq = newest_first(seq);
    let list = items(&seq, JournalView::Turns, true, true);
    assert_eq!(list.iter().filter(|i| matches!(i, JournalItem::Header { .. })).count(), 1);
    let list = items(&events, JournalView::Turns, false, true);
    assert!(list.iter().all(|i| !matches!(i, JournalItem::Header { .. })));
}

// Point 2 (A01) · le jour est dit dans l'en-tête quand il change, même dans une session.
#[test]
fn en_tetes_et_jours() {
    let day = |ts: i64| NaiveDate::from_ymd_opt(2026, 12, if ts < 1_050_000 { 17 } else { 18 });
    let mut events = full_turn(A, 1, 0);
    events.extend(full_turn(A, 2, 60));
    events.extend(full_turn(B, 1, 80));
    let events = newest_first(events);
    let list = journal_items(&events, JournalView::Turns, &Grouping { headers: true, complete: true, day_of: &day, working: &idle });
    let heads: Vec<(String, Option<u32>)> = list
        .iter()
        .filter_map(|i| if let JournalItem::Header { task_id, day } = i { Some((task_id.clone(), day.map(|d| d.day()))) } else { None })
        .collect();
    assert_eq!(heads, [(B.to_string(), Some(18)), (A.to_string(), None), (A.to_string(), Some(17))]);
    let today = NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
    assert_eq!(day_label(today, today), "Today");
    assert_eq!(day_label(today.pred_opt().unwrap(), today), "Yesterday");
    assert_eq!(day_label(NaiveDate::from_ymd_opt(2026, 12, 4).unwrap(), today), "Dec 4, 2026");
    with_language(Language::French, || {
        assert_eq!(day_label(today, today), "Aujourd’hui");
        assert_eq!(day_label(NaiveDate::from_ymd_opt(2026, 12, 4).unwrap(), today), "04/12/2026");
    });
}

// Point 5 (A01) · un événement sans `turn` a sa ligne, à sa place dans le temps.
#[test]
fn evenements_hors_tour() {
    let mut events = vec![ev(1, A, None, "task.created", json!({"repo": "/src/app", "base": "0123456789"}))];
    events.extend(full_turn(A, 1, 10));
    events.push(ev(30, A, None, "project.trusted", json!({"project": "/src/app"})));
    events.push(ev(31, A, None, "task.engine_exited", json!({"engine": "codex"})));
    let events = newest_first(events);
    let list = items(&events, JournalView::Turns, false, true);
    assert_eq!(rows(&list, &events), ["task.engine_exited", "project.trusted", "turn 1", "task.created"]);
    assert_eq!(fill_need(&events), FillNeed { rows: 4, cut: false });
}

// Point 3 (A01) · un type inconnu n'est jamais caché sans être compté.
#[test]
fn type_inconnu() {
    let mut events = full_turn(A, 1, 10);
    events.push(ev(15, A, Some(1), "engine.nouveau_type", json!({"x": 1})));
    events.push(ev(40, A, None, "orchestration.inconnu", json!({})));
    let events = newest_first(events);
    let list = items(&events, JournalView::Turns, false, true);
    let t = turns(&list)[0];
    assert!(t.technical.iter().any(|&i| events[i].kind == "engine.nouveau_type"));
    assert_eq!(t.len(), 12);
    assert!(list.iter().any(|i| matches!(i, JournalItem::Event(e) if events[*e].kind == "orchestration.inconnu")));
    let counted: usize = list.iter().map(|i| match i { JournalItem::Turn(t) => t.len(), JournalItem::Event(_) => 1, _ => 0 }).sum();
    assert_eq!(counted, events.len());
}

#[test]
fn journal_vide() {
    for view in JournalView::EVERY {
        assert!(items(&[], view, true, true).is_empty());
    }
    assert_eq!(fill_need(&[]), FillNeed { rows: 0, cut: false });
}

// Point 4 (A01) · « Problèmes » : échecs, interruptions, refus ; ni un tour terminé sans refus,
// ni un arrêt voulu, ni un tour sans fin écrite.
#[test]
fn vue_problemes() {
    let mut events = full_turn(A, 1, 0);
    events.extend(vec![
        ev(20, A, Some(2), "turn.started", json!({"consigne": "Casse"})),
        ev(21, A, Some(2), "turn.failed", json!({"error": "boom"})),
        ev(22, A, None, "task.engine_exited", json!({"engine": "codex"})),
        ev(23, A, None, "project.trusted", json!({"project": "/src"})),
        ev(24, A, Some(3), "turn.started", json!({"consigne": "Refusé"})),
        ev(25, A, Some(3), "permission.decided", json!({"by": "policy", "decision": {"decision": "deny"}})),
        ev(26, A, Some(3), "turn.finished", json!({})),
        ev(27, A, None, "task.engine_restart_failed", json!({})),
        ev(28, A, Some(4), "turn.started", json!({"consigne": "Stop"})),
        ev(29, A, Some(4), "turn.failed", json!({"error": "stopped by the user", "reason": "interrupted"})),
        ev(30, A, Some(5), "turn.started", json!({"consigne": "Sans fin"})),
    ]);
    let events = newest_first(events);
    let list = items(&events, JournalView::Problems, false, true);
    assert_eq!(rows(&list, &events), ["task.engine_restart_failed", "turn 3", "task.engine_exited", "turn 2"]);
    let clean = newest_first(full_turn(A, 1, 0));
    assert!(items(&clean, JournalView::Problems, true, true).is_empty());
    assert_eq!(problems_empty(false), "No failures, interruptions or refusals in the log.");
    assert!(problems_empty(true).contains("Load older entries"));
}

// Point 4 (A01) · « Tous les événements » : chaque événement, du plus récent au plus ancien.
#[test]
fn vue_tous() {
    let mut events = full_turn(A, 1, 0);
    events.push(ev(50, B, None, "task.created", json!({})));
    let events = newest_first(events);
    let list = items(&events, JournalView::All, true, true);
    assert_eq!(list.len(), events.len() + 2);
    assert!(matches!(&list[0], JournalItem::Header { task_id, .. } if task_id == B));
    assert!(matches!(&list[1], JournalItem::Event(e) if events[*e].seq == 50));
    assert!(matches!(&list[2], JournalItem::Header { task_id, .. } if task_id == A));
    let seqs: Vec<i64> = list.iter().filter_map(|i| if let JournalItem::Event(e) = i { Some(events[*e].seq) } else { None }).collect();
    assert!(seqs.windows(2).all(|w| w[0] > w[1]));
    assert_eq!(items(&events, JournalView::All, false, true).len(), events.len());
}

// Lecteur d'écran : un nom complet ; textes en anglais et en français.
#[test]
fn textes_et_noms() {
    let t1 = Some(3);
    let events = newest_first(vec![
        ev(1, A, t1, "turn.started", json!({"consigne": "Corrige\u{200B} le test"})),
        ev(2, A, t1, "tool.denied", json!({})),
        ev(62, A, t1, "turn.failed", json!({"error": "quota"})),
    ]);
    let list = items(&events, JournalView::Turns, false, true);
    let t = turns(&list)[0];
    assert_eq!(turn_name(t, "14:02:31", false), "14:02:31 · Corrige\\u{200B} le test · Failed · 1 min 1 s · 1 refusal · quota · turn 3");
    assert_eq!(technical_toggle(1, false), "Show 1 technical event");
    assert_eq!(technical_toggle(4, true), "Hide technical events");
    assert_eq!(show_more(1949), "Show more (1949 left)");
    assert_eq!(JournalView::EVERY.map(JournalView::label), ["Turns", "Problems", "All events"]);
    with_language(Language::French, || {
        assert_eq!(turn_name(t, "14:02:31", false), "14:02:31 · Corrige\\u{200B} le test · Échec · 1 min 1 s · 1 refus · quota · tour 3");
        assert_eq!(technical_toggle(12, false), "Afficher les 12 événements techniques");
        assert_eq!(technical_toggle(1, false), "Afficher l’événement technique");
        assert_eq!(show_more(1949), "Afficher la suite (1949 restants)");
        assert_eq!(refusals_label(2), "2 refus");
        assert_eq!(JournalView::EVERY.map(JournalView::label), ["Tours", "Problèmes", "Tous les événements"]);
        assert_eq!(
            [TurnState::Finished, TurnState::Failed, TurnState::Stopped, TurnState::Interrupted, TurnState::Running, TurnState::NoEnd, TurnState::Unknown].map(state_label),
            ["Terminé", "Échec", "Arrêté", "Interrompu", "En cours", "Fin non écrite", "État non lu"]
        );
        assert_eq!(Step::Checkpoint.label(), "Point de contrôle");
        assert_eq!(problems_empty(false), "Aucun échec, aucune interruption ni aucun refus dans le journal.");
    });
}

// Point 4 · lecture d'appoint : tant que d'autres événements peuvent suivre et qu'il manque
// des lignes, ou qu'un tour attend son début, au plus `extra_pages` pages de plus.
#[test]
fn lecture_d_appoint() {
    let fill = JOURNAL_FILL;
    let need = |rows, cut| FillNeed { rows, cut };
    assert_eq!((fill.page, fill.extra_pages), (500, 3), "500 par page, 2 000 événements par geste au plus");
    assert!(fill.wants_more(0, need(2, false), 0, true), "deux tours : on relit");
    assert!(!fill.wants_more(0, need(2, false), 0, false), "plus rien à lire");
    assert!(!fill.wants_more(0, need(2, true), fill.extra_pages, true), "borné");
    assert!(!fill.wants_more(10, need(10 + fill.wanted, false), 1, true), "assez de lignes");
    assert!(fill.wants_more(10, need(10 + fill.wanted, true), 1, true), "assez de lignes, mais un tour attend son début");
    assert!(fill.wants_more(10, need(11, false), 1, true), "« Plus ancien » compte les lignes gagnées");
    // Un long tour coupé, puis son début lu.
    let mut long = vec![ev(0, A, Some(1), "turn.started", json!({"consigne": "Gros"}))];
    long.extend((1..40).map(|i| ev(i, A, Some(1), "kernel.output", json!({}))));
    let long = newest_first(long);
    assert_eq!(fill_need(&long[..30]), FillNeed { rows: 1, cut: true });
    assert_eq!(fill_need(&long), FillNeed { rows: 1, cut: false });
}

/// Un tour de recette de 2 000 événements (Kernel) : outils, sorties, décisions, réponses.
fn two_thousand(task: &str, from: i64) -> Vec<JournalEvent> {
    let t = Some(1);
    let mut events = vec![ev(from, task, t, "turn.started", json!({"consigne": "Gros tour\nsuite", "repo": "/src/app"}))];
    let mut seq = from + 1;
    let mut call = 0;
    while events.len() < 1999 {
        call += 1;
        let id = format!("c{call}");
        for (kind, payload) in [
            ("tool.requested", json!({"toolId": id, "name": "run_code", "input": {"code": "print(1)"}})),
            ("permission.decided", json!({"by": "policy", "decision": {"decision": "allow"}, "key": "tool:run_code"})),
            ("kernel.exec", json!({"toolId": id, "code": "print(1)"})),
            ("kernel.output", json!({"toolId": id, "stream": "stdout", "text": "1\n"})),
            ("kernel.result", json!({"toolId": id, "outcome": {"status": "ok", "durationMs": 3}})),
            ("engine.codex.usage", json!({"tokenUsage": {"total": {"totalTokens": 9}}})),
            ("engine.message", json!({"text": "Étape faite."})),
        ] {
            if events.len() < 1999 {
                events.push(ev(seq, task, t, kind, payload));
                seq += 1;
            }
        }
    }
    events.push(ev(seq, task, t, "turn.finished", json!({"executed": call, "denied": 0})));
    events
}

// Point 4 · 2 000 événements dans un tour : une ligne, sa consigne et sa durée dès que son
// début est lu ; tout compté ; le regroupement mesuré.
#[test]
fn deux_mille_evenements() {
    let events = newest_first(two_thousand(A, 0));
    assert_eq!(events.len(), 2000);
    let started = std::time::Instant::now();
    let list = items(&events, JournalView::Turns, true, true);
    let spent = started.elapsed();
    assert_eq!(list.len(), 2, "un en-tête et un tour");
    let t = turns(&list)[0];
    assert_eq!(t.len(), 2000);
    assert_eq!(prompt_text(t, false), "Gros tour");
    assert_eq!(turn_duration(t).as_deref(), Some("33 min 19 s"));
    assert_eq!(t.steps.len() + t.technical.len(), 2000);
    assert_eq!(fill_need(&events), FillNeed { rows: 1, cut: false });
    // Les 500 derniers seulement : une ligne qui dit attendre son début.
    let first = items(&events[..500], JournalView::Turns, true, false);
    let t = turns(&first)[0];
    assert_eq!((t.head, t.len()), (Head::Unread, 500));
    assert_eq!(prompt_text(t, true), "Reading the start of the turn…");
    let mut regroup = Vec::new();
    for view in JournalView::EVERY {
        let at = std::time::Instant::now();
        let _ = items(&events, view, true, true);
        regroup.push((view, at.elapsed()));
    }
    eprintln!("JRN-A02 mesure · regroupement de 2 000 événements : {spent:?} (Tours) ; {regroup:?}");
    assert!(spent < std::time::Duration::from_millis(500), "{spent:?}");
}

// Transcription proche du réel, Kernel : un tour avec refus (hôte et outil), un arrêt voulu,
// puis un tour en cours tant que la session travaille.
#[test]
fn transcription_kernel() {
    let mut events = vec![
        ev(1, A, None, "task.created", json!({"engine": "codex", "repo": "/src/app", "base": "0123456789abcdef", "permissionMode": "auto"})),
        ev(2, A, Some(1), "turn.started", json!({"consigne": "Ajoute un test pour le parseur", "repo": "/src/app"})),
        ev(3, A, Some(1), "turn.prompt_accepted", json!({})),
        ev(4, A, Some(1), "engine.codex.tools", json!({"version": "0.164.0"})),
        ev(5, A, Some(1), "tool.requested", json!({"toolId": "c1", "name": "run_code", "input": {"code": "open('t.py','w')"}})),
        ev(6, A, Some(1), "permission.decided", json!({"by": "policy", "decision": {"decision": "allow"}, "key": "tool:run_code"})),
        ev(7, A, Some(1), "kernel.exec", json!({"toolId": "c1", "code": "open('t.py','w')"})),
        ev(8, A, Some(1), "permission.decided", json!({"by": "policy", "decision": {"decision": "deny", "reason": "host call refused"}, "key": "host:fs.write"})),
        ev(9, A, Some(1), "kernel.result", json!({"toolId": "c1", "outcome": {"status": "error", "durationMs": 4}})),
        ev(10, A, Some(1), "tool.requested", json!({"toolId": "c2", "name": "run_code", "input": {"code": "rm -rf build"}})),
        ev(11, A, Some(1), "permission.card", json!({"summary": "rm -rf build"})),
        ev(12, A, Some(1), "permission.decided", json!({"by": "human", "decision": {"decision": "deny", "reason": "non"}})),
        ev(13, A, Some(1), "tool.denied", json!({"toolId": "c2", "reason": "non"})),
        ev(14, A, Some(1), "engine.message", json!({"text": "Je ne peux pas écrire le fichier."})),
        ev(15, A, Some(1), "engine.codex.usage", json!({"tokenUsage": {"total": {"totalTokens": 1200}}})),
        ev(16, A, Some(1), "checkpoint.created", json!({"commit": "95d2d976aa", "changes": []})),
        ev(17, A, Some(1), "turn.finished", json!({"executed": 1, "denied": 0, "checkpoint": "95d2d976aa"})),
        ev(18, A, Some(2), "turn.started", json!({"consigne": "Relance la suite complète"})),
        ev(19, A, Some(2), "tool.requested", json!({"toolId": "c3", "name": "run_code", "input": {"code": "pytest"}})),
        ev(20, A, Some(2), "kernel.exec", json!({"toolId": "c3", "code": "pytest"})),
        ev(21, A, Some(2), "kernel.output", json!({"toolId": "c3", "stream": "stdout", "text": "....\n"})),
        ev(30, A, Some(2), "checkpoint.created", json!({"commit": "a1b2c3d4e5", "changes": []})),
        ev(31, A, Some(2), "turn.failed", json!({"error": "stopped by the user", "reason": "interrupted"})),
        ev(32, A, None, "task.engine_exited", json!({"engine": "codex"})),
        ev(40, A, Some(3), "turn.started", json!({"consigne": "Corrige seulement le premier échec"})),
        ev(41, A, Some(3), "turn.prompt_accepted", json!({})),
    ];
    events = newest_first(events);
    let working = |t: &str| t == A;
    let list = items_working(&events, JournalView::Turns, &working);
    assert_eq!(rows(&list, &events), ["turn 3", "task.engine_exited", "turn 2", "turn 1", "task.created"]);
    let (t1, t2, t3) = (find(&list, A, 1), find(&list, A, 2), find(&list, A, 3));
    assert_eq!((t1.state, t1.refusals), (TurnState::Finished, Some(2)), "refus de l'hôte + c2 (décision et tool.denied : un)");
    assert_eq!(turn_meta(t1), ["15 s", "2 refusals"]);
    assert_eq!((t2.state, t2.is_problem(), error_text(t2)), (TurnState::Stopped, false, None));
    assert_eq!(t3.state, TurnState::Running);
    // La session ne travaille plus (l'app relancée sans fin écrite) : neutre.
    assert_eq!(find(&items(&events, JournalView::Turns, false, true), A, 3).state, TurnState::NoEnd);
    // « Problèmes » : le tour aux refus et le moteur arrêté, pas l'arrêt voulu.
    let list = items_working(&events, JournalView::Problems, &working);
    assert_eq!(rows(&list, &events), ["task.engine_exited", "turn 1"]);
}

// Transcription proche du réel, Bash : aucune fin écrite pour un tour réussi (le démon passe à
// `idle`), un échec avec motif, `task.model_selected` au `seq` du dernier événement.
#[test]
fn transcription_bash() {
    let b = |seq: i64, turn: Option<i64>, kind: &str, payload: Value| ev(seq, B, turn, kind, payload);
    let events = newest_first(vec![
        b(1, None, "task.created", json!({"engine": "claude", "instance": "claude", "repo": "/src/app", "inPlace": true, "permissionMode": "auto"})),
        b(2, Some(1), "turn.started", json!({"repo": "/src/app", "consigne": "Liste les fichiers modifiés"})),
        b(3, Some(1), "budget.usage", json!({"models": [{"model": "claude-sonnet-5-5", "input": 1200, "output": 300}], "usd": 0.01})),
        b(4, Some(1), "engine.claude.context", json!({"usedTokens": 1500, "maxTokens": 200000})),
        b(5, Some(1), "tool.requested", json!({"name": "bash"})),
        b(6, Some(1), "tool.requested", json!({"name": "bash"})),
        b(7, Some(2), "turn.started", json!({"repo": "/src/app", "consigne": "Lance les tests"})),
        b(8, Some(2), "budget.usage", json!({"models": [], "usd": null})),
        b(9, Some(2), "turn.failed", json!({"error": "Claude usage limit reached", "refusal": {"kind": "quota"}})),
        b(10, Some(3), "turn.started", json!({"repo": "/src/app", "consigne": "Réessaie"})),
        b(10, None, "task.model_selected", json!({"engine": "claude", "model": "claude-sonnet-5-5", "effort": "high", "fast": false})),
    ]);
    // Le démon au repos : aucun tour en cours, aucun « problème » pour des tours sans fin écrite.
    let list = items(&events, JournalView::Turns, false, true);
    assert_eq!(rows(&list, &events), ["turn 3", "task.model_selected", "turn 2", "turn 1", "task.created"]);
    assert_eq!(find(&list, B, 1).state, TurnState::NoEnd);
    assert_eq!(find(&list, B, 1).steps.len(), 2);
    assert_eq!(find(&list, B, 3).state, TurnState::NoEnd);
    let t2 = find(&list, B, 2);
    assert_eq!((t2.state, error_text(t2).as_deref()), (TurnState::Failed, Some("Claude usage limit reached")));
    let problems = items(&events, JournalView::Problems, false, true);
    assert_eq!(rows(&problems, &events), ["turn 2"]);
    // La session travaille : son dernier tour est en cours, les précédents restent neutres.
    let working = |t: &str| t == B;
    let list = items_working(&events, JournalView::Turns, &working);
    assert_eq!((find(&list, B, 3).state, find(&list, B, 1).state), (TurnState::Running, TurnState::NoEnd));
    // Deux événements de même `seq` : deux lignes, deux clés.
    let all = items(&events, JournalView::All, false, true);
    let keys: HashSet<String> = all.iter().filter_map(|i| if let JournalItem::Event(e) = i { Some(event_key(&events[*e])) } else { None }).collect();
    assert_eq!(keys.len(), events.len());
}
