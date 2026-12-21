//! US28 · T142 : tableau des départs, causes d'attente sans déduction, portée de l'arrêt et
//! issues de commande, en anglais et en français. Données synthétiques uniquement.

use inser_core::i18n::{Language, with_language};

use super::*;
use crate::harness::{PlanHold, WorkerSession as HostWorker};
use crate::thread::mission::MissionNode;

const W1: &str = "desk-1795950000000-coord-w1";

fn node(id: &str, title: &str, after: &[&str]) -> MissionNode {
    MissionNode { id: id.into(), title: title.into(), after: after.iter().map(|a| a.to_string()).collect(), ..Default::default() }
}

/// A tourne (W1), B dépend de A, C n'a pas de prérequis.
fn journal() -> MissionView {
    let mut a = node("a", "Schema", &[]);
    a.task = Some(W1.into());
    a.state = "working".into();
    MissionView { plan: Some("p1".into()), automatic: false, nodes: vec![a, node("b", "Route", &["a"]), node("c", "Tests", &[])] }
}

fn host(state: &str) -> WorkerSessions {
    WorkerSessions {
        enabled: true,
        workers: vec![HostWorker {
            task_id: W1.into(),
            title: "Schema".into(),
            engine: "codex".into(),
            state: state.into(),
            worktree: Some("worktrees/w1".into()),
            checkpoint: None,
            detail: None,
        }],
        plan: None,
    }
}

fn plan(paused: bool, holds: Vec<PlanHold>) -> PlanControlState {
    PlanControlState { paused, holds }
}

fn slot_hold(node: &str) -> PlanHold {
    PlanHold { plan: "p1".into(), node: node.into(), state: "waiting".into(), reason: "No free worker slot.".into(), action: "Wait.".into() }
}

fn wait<'a>(rows: &'a [DepartureRow], node: &str) -> Option<&'a WaitCause> {
    rows.iter().find(|r| r.node == node).and_then(|r| r.wait.as_ref())
}

fn none(_: &str) -> Option<TaskState> {
    None
}

#[test]
fn mission_rpc4_us28_causes_d_attente_lues_sans_deduction() {
    let workers = host("working");
    // AC-28.1 : avant la pause, A est suivie, B attend A, C attend la place que l'hôte décrit.
    let rows = departure_board(&journal(), Some(&workers), Some(&plan(false, vec![slot_hold("c")])), none);
    let a = &rows[0];
    assert_eq!(a.attempt, Attempt::Worker(W1.into()));
    assert_eq!(a.plan_state, "working");
    assert!(matches!(&a.session, SessionRead::Host(w) if w.state == "working"));
    assert_eq!(a.worktree(), Some("worktrees/w1"));
    assert_eq!(a.last_point(), None, "aucun dernier point inventé");
    assert_eq!(a.wait, None);
    assert_eq!(wait(&rows, "b"), Some(&WaitCause::Prerequisite(vec!["Schema".into()])));
    assert_eq!(wait(&rows, "c"), Some(&WaitCause::Held("No free worker slot.".into())));
    assert_eq!(rows[1].after[0].state, PrerequisiteState::Pending);

    // En pause : la pause l'emporte sur le blocage décrit ; A garde son état et sa session.
    let paused = departure_board(&journal(), Some(&workers), Some(&plan(true, vec![slot_hold("c")])), none);
    assert_eq!(wait(&paused, "c"), Some(&WaitCause::Paused));
    assert_eq!(paused[1].wait, Some(WaitCause::Prerequisite(vec!["Schema".into()])));
    assert_eq!(paused[0].wait, None);
    assert_eq!(paused[0].hold, None);
    assert_eq!(paused[2].hold.as_ref().map(|h| h.reason.as_str()), Some("No free worker slot."));

    // AC-28.2 : A échoue (session seule, puis plan) ; à la reprise C est éligible, B bloquée.
    let failed = host("failed");
    for view in [journal(), {
        let mut j = journal();
        j.nodes[0].state = "failed".into();
        j
    }] {
        let rows = departure_board(&view, Some(&failed), Some(&plan(false, vec![])), none);
        assert_eq!(wait(&rows, "b"), Some(&WaitCause::PrerequisiteFailed(vec!["Schema".into()])));
        assert_eq!(wait(&rows, "c"), Some(&WaitCause::Eligible));
        // La reprise n'invente aucun départ : seule A a une tentative.
        assert_eq!(rows.iter().filter(|r| r.worker().is_some()).count(), 1);
    }
    // L'état du plan dans le journal et celui de la session restent distincts.
    let rows = departure_board(&journal(), Some(&failed), Some(&plan(false, vec![])), none);
    assert_eq!(rows[0].plan_state, "working");
    assert!(matches!(&rows[0].session, SessionRead::Host(w) if w.state == "failed"));

    // Données absentes : ni état du plan ni liste, la fenêtre seule ; rien n'est supposé.
    let rows = departure_board(&journal(), None, None, |id| (id == W1).then_some(TaskState::Running));
    assert_eq!(rows[0].session, SessionRead::Local(TaskState::Running));
    assert_eq!(wait(&rows, "c"), Some(&WaitCause::PlanUnknown));
    assert_eq!(worktree_label(&rows[0]), "Worktree not reported by the host");
    let rows = departure_board(&journal(), None, None, none);
    assert_eq!(rows[0].session, SessionRead::Unknown);

    // Intention sans preuve de départ, prérequis absent du plan lu.
    let mut view = journal();
    view.nodes[2].state = "uncertain".into();
    view.nodes[1].after.push("z".into());
    let rows = departure_board(&view, Some(&workers), Some(&plan(false, vec![])), none);
    assert_eq!(rows[2].attempt, Attempt::Unconfirmed);
    assert_eq!(wait(&rows, "c"), Some(&WaitCause::Unconfirmed));
    assert_eq!(rows[1].after[1].state, PrerequisiteState::Missing);
    assert_eq!(wait(&rows, "b"), Some(&WaitCause::Prerequisite(vec!["Schema".into(), "z".into()])));
}

#[test]
fn mission_rpc4_us28_libelles_portee_et_issues_en_anglais_et_en_francais() {
    let target = PlanTarget { task_id: "coord".into(), call: "appel".into(), plan: "p1".into(), epoch: 3 };
    let scope = StopScope {
        target: target.clone(),
        coordinator_running: true,
        coordinator_turn: None,
        active_workers: Some(vec![(W1.into(), "Schema".into())]),
        pending: vec!["Route".into(), "Tests".into()],
    };
    let en = scope_lines(&scope).join("\n");
    assert!(en.contains("The coordinator’s current turn may be interrupted."), "{en}");
    assert!(en.contains("Running workers that may be interrupted: Schema (desk-1795950000000-coord-w1)"), "{en}");
    assert!(en.contains("Steps with no confirmed start: Route, Tests."), "{en}");
    assert!(en.contains("Resuming does not restart interrupted work."), "{en}");
    let fr = with_language(Language::French, || scope_lines(&scope).join("\n"));
    assert!(fr.contains("Le tour en cours du coordinateur peut être interrompu."), "{fr}");
    assert!(fr.contains("Travailleurs en cours qui peuvent être interrompus : Schema"), "{fr}");
    assert!(fr.contains("Étapes sans départ confirmé : Route, Tests."), "{fr}");
    let unknown = StopScope { active_workers: None, coordinator_running: false, ..scope.clone() };
    assert!(scope_lines(&unknown).join(" ").contains("every worker of this coordinator may be interrupted"));
    assert!(with_language(Language::French, || scope_lines(&unknown).join(" ")).contains("tous les travailleurs de ce coordinateur"));

    // La reprise confirmée n'annonce aucun travail ; une issue inconnue ne promet aucun renvoi.
    let resumed = SentCommand { action: PlanAction::Resume, plan: "p1".into(), epoch: 3, ticket: 1, outcome: CommandOutcome::Confirmed };
    let line = outcome_line(&resumed, 3).expect("issue");
    assert!(line.contains("No new worker is announced"), "{line}");
    assert!(with_language(Language::French, || outcome_line(&resumed, 3)).unwrap().contains("Aucun nouveau travailleur n’est annoncé"));
    assert_eq!(outcome_line(&resumed, 4), None, "une confirmation d'un ancien lien ne se répète pas");
    let lost = SentCommand { action: PlanAction::Stop, outcome: CommandOutcome::Unknown("perdu".into()), ..resumed.clone() };
    for epoch in [3, 4] {
        let line = outcome_line(&lost, epoch).expect("issue inconnue gardée");
        assert!(line.contains("Stop of plan p1 was sent but its outcome is unknown (perdu). Nothing will be resent."), "{line}");
    }
    assert!(with_language(Language::French, || outcome_line(&lost, 4)).unwrap().contains("Rien ne sera renvoyé."));
    assert_eq!(outcome_line(&SentCommand { outcome: CommandOutcome::InFlight, ..lost.clone() }, 3), None);

    // Une commande sans réponse devient incertaine au changement de lien ; une réponse
    // tardive de l'ancien lien ne la remplace pas.
    let mut departures = Departures::default();
    departures.sent("coord", PlanAction::Stop, "p1".into(), 3, 7);
    departures.new_epoch();
    assert!(matches!(departures.commands["coord"].outcome, CommandOutcome::Unknown(_)));
    departures.answered("coord", 4, 7, CommandOutcome::Confirmed);
    assert!(matches!(departures.commands["coord"].outcome, CommandOutcome::Unknown(_)));

    // Libellés des états, des prérequis et des causes dans les deux langues.
    assert_eq!(wait_label(&WaitCause::Eligible), "Eligible, no departure confirmed yet");
    assert_eq!(with_language(Language::French, || wait_label(&WaitCause::Eligible)), "Éligible, aucun départ confirmé");
    assert_eq!(with_language(Language::French, || wait_label(&WaitCause::Paused)), "Départs en pause");
    assert_eq!(prerequisites_label(&[]), "No prerequisite declared");
    let after = [Prerequisite { id: "a".into(), title: "Schema".into(), state: PrerequisiteState::Failed }];
    assert_eq!(with_language(Language::French, || prerequisites_label(&after)), "Après Schema (en échec)");
    assert_eq!(plan_state_label(""), "Planned");
    assert_eq!(with_language(Language::French, || plan_state_label("interrupted")), "Interrompue");
    assert!(attempt_label(&Attempt::Worker(W1.into())).contains("attempt number not reported"));
    assert_eq!(session_label(&SessionRead::Unknown), "Session status not reported");
}

#[test]
fn mission_rpc4_us28_droits_absents_expliques() {
    let none = PlanRights { workers_list: false, start_workers: Err("Workers require a Git worktree."), plan_state: false, plan_control: false };
    let lines = none.missing();
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert!(lines[2].contains("pause, resume and stop are unavailable here. Nothing will be sent."));
    assert!(lines[3].ends_with("Workers require a Git worktree."));
    // L'état du plan joint à la liste suffit à le consulter ; seule la commande manque.
    let read_only = PlanRights { workers_list: true, start_workers: Ok(()), plan_state: false, plan_control: false };
    assert_eq!(read_only.missing().len(), 1);
    let fr = with_language(Language::French, || read_only.missing());
    assert!(fr[0].contains("Cet hôte n’offre aucune commande de plan"), "{fr:?}");
    let full = PlanRights { workers_list: true, start_workers: Ok(()), plan_state: true, plan_control: true };
    assert!(full.missing().is_empty());
}

#[test]
fn mission_rpc4_us28_une_lecture_du_journal_en_erreur_retire_la_portee() {
    let mut d = Departures::default();
    let key = "session";
    d.note_read(key, Some(journal()), Some(host("working")));
    d.note_read(key, None, Some(host("working")));
    assert!(d.reads[key].journal.is_none());
}

#[test]
fn mission_rpc4_us28_une_reponse_avant_rupture_ne_valide_pas_la_nouvelle_connexion() {
    let mut d = Departures::default();
    d.sent("coord", PlanAction::Stop, "p1".into(), 9, 6);
    d.new_epoch();
    d.answered("coord", 9, 6, CommandOutcome::Confirmed);
    assert!(matches!(d.commands["coord"].outcome, CommandOutcome::Unknown(_)));
}

#[test]
fn mission_rpc4_us28_le_journal_numerote_chaque_depart_du_bon_plan() {
    use crate::harness::JournalEvent;
    use crate::thread::mission::read_mission;
    use serde_json::json;
    let ev = |seq: i64, kind: &str, data: serde_json::Value| JournalEvent {
        seq, ts_ms: seq, task_id: "c".into(), turn: Some(4), kind: kind.into(),
        payload: data.as_object().unwrap().clone(),
    };
    for (number, expected) in [(json!(1), "attempt 1"), (json!("1"), "attempt number not reported"),
        (json!(-1), "attempt number not reported"), (json!(0), "attempt number not reported")] {
        let events = [
            ev(1, "plan.declared", json!({"toolId":"k","plan":"p1","nodes":[{"id":"a","title":"A"}]})),
            ev(2, "plan.attempt_intent", json!({"plan":"p2","node":"a","attempt":5})),
            ev(3, "plan.attempt_intent", json!({"plan":"p1","node":"a","attempt":number})),
            ev(4, "worker.spawned", json!({"plan":"p1","node":"a","task":W1})),
        ];
        let j = read_mission(&events, "c", Some(4), "k");
        let board = departure_board(&j, None, None, none);
        let label = attempt_label(&board[0].attempt);
        assert!(label.contains(expected), "{label}");
        assert_eq!(board[0].worker(), Some(W1));
    }
}
