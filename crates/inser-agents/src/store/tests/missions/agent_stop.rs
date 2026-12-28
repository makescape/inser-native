//! T137 · US27 (FR-027, AC-27.1 à .3, SC-027) : arrêter un seul enfant du tour.
//!
//! Un parent au tour 4 avec deux enfants homonymes, un travailleur qui a sa propre session, et
//! les trois réponses de `harness_interrupt_agent`. Le harness est un double local : il note
//! chaque appel, sert le transcript du parent et répond à l'arrêt ciblé comme on le lui dit (tout
//! de suite, jamais, ou plus tard). Aucun appel ne doit jamais viser `harness_interrupt`,
//! `harness_stop` ni `harness_close`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use futures::FutureExt as _;
use futures::channel::oneshot;
use gpui_kit::{Entity, TestAppContext};
use serde_json::{Value, json};

use super::super::common::*;
use crate::harness::*;
use crate::store::*;
use crate::thread::agents::*;

const P: &str = "desk-1795940000000-parent";
const W: &str = "desk-1795940000000-parent-w1";

/// La réponse du double à un arrêt ciblé.
enum Reply {
    Now(Result<Value, String>),
    /// La réponse n'arrive que lorsque le test l'envoie (ou jamais, émetteur abandonné).
    Later(oneshot::Receiver<Result<Value, String>>),
}

#[derive(Clone, Default)]
struct Double {
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    replies: Arc<Mutex<VecDeque<Reply>>>,
    transcript: Arc<Mutex<Vec<Entry>>>,
}

impl Double {
    fn reply(&self, value: Value) {
        self.replies.lock().unwrap().push_back(Reply::Now(Ok(value)));
    }
    fn fail(&self, error: &str) {
        self.replies.lock().unwrap().push_back(Reply::Now(Err(error.into())));
    }
    fn later(&self) -> oneshot::Sender<Result<Value, String>> {
        let (tx, rx) = oneshot::channel();
        self.replies.lock().unwrap().push_back(Reply::Later(rx));
        tx
    }
    fn set_transcript(&self, entries: Vec<Entry>) {
        *self.transcript.lock().unwrap() = entries;
    }
    fn calls_to(&self, method: &str) -> Vec<Value> {
        self.calls.lock().unwrap().iter().filter(|(m, _)| m == method).map(|(_, p)| p.clone()).collect()
    }
    /// Aucun arrêt global ni fermeture, jamais.
    fn no_global_stop(&self) {
        for method in ["harness_interrupt", "harness_stop", "harness_close", "harness_plan_control"] {
            assert!(self.calls_to(method).is_empty(), "{method} appelé : {:?}", self.calls.lock().unwrap());
        }
    }
}

impl HarnessTransport for Double {
    fn call(&self, method: &str, params: Value) -> HarnessFuture<Value> {
        self.calls.lock().unwrap().push((method.to_string(), params));
        match method {
            "harness_interrupt_agent" => match self.replies.lock().unwrap().pop_front() {
                Some(Reply::Now(r)) => futures::future::ready(r).boxed(),
                Some(Reply::Later(rx)) => rx.map(|r| r.unwrap_or_else(|_| Err("canal fermé".into()))).boxed(),
                None => futures::future::ready(Err("aucune réponse prévue".into())).boxed(),
            },
            "harness_transcript" => {
                let calls = self.calls.lock().unwrap();
                let parent = calls.last().is_some_and(|(_, p)| p["taskId"] == P);
                let entries = if parent { self.transcript.lock().unwrap().clone() } else { vec![] };
                futures::future::ready(Ok(serde_json::to_value(entries).unwrap())).boxed()
            }
            _ => futures::future::ready(Err(format!("méthode inattendue : {method}"))).boxed(),
        }
    }
    fn subscribe(&self, _sink: EventSink) -> HarnessFuture<Subscription> {
        futures::future::ready(Err("aucun abonnement dans ce test".into())).boxed()
    }
}

fn entry(seq: i64, turn: i64, role: Role, block: Block) -> Entry {
    Entry { v: 1, seq, ts_ms: seq * 1000, turn: Some(turn), role, message: None, content: vec![block], origin: None }
}

fn started(seq: i64, turn: i64, id: &str, title: &str) -> Entry {
    let block = Block::Agent {
        agent_id: id.into(),
        step: "started".into(),
        engine: Some("codex".into()),
        agent: None,
        title: Some(title.into()),
        text: Some("Cherche".into()),
        ok: None,
    };
    entry(seq, turn, Role::System, block)
}

fn step(seq: i64, turn: i64, id: &str, step: &str, text: &str, ok: Option<bool>) -> Entry {
    let block = Block::Agent {
        agent_id: id.into(),
        step: step.into(),
        engine: None,
        agent: None,
        title: None,
        text: Some(text.into()),
        ok,
    };
    entry(seq, turn, Role::System, block)
}

fn delegate(seq: i64, turn: i64, id: &str) -> Entry {
    entry(seq, turn, Role::Assistant, Block::ToolUse { id: id.into(), name: "delegate".into(), input: json!({}), executor: Executor::Harness })
}

/// Tour 4 : deux enfants homonymes « Recherche », A (`d4-1`) et B (`d4-2`), A a déjà parlé.
fn turn_4() -> Vec<Entry> {
    vec![
        entry(1, 4, Role::User, Block::text("Compare les deux pistes.")),
        delegate(2, 4, "d4"),
        started(3, 4, "d4-1", "Recherche"),
        started(4, 4, "d4-2", "Recherche"),
        step(5, 4, "d4-1", "message", "Je lis la première piste.", None),
    ]
}

fn key(turn: u32, id: &str) -> ChildKey {
    ChildKey { task_id: P.into(), turn, agent_id: id.into() }
}

/// Le store prêt : lien Kernel RPC 4 annonçant l'arrêt ciblé, le parent en cours au tour 4, un
/// travailleur en cours avec sa propre session.
fn ready(cx: &mut TestAppContext) -> (Entity<AgentsStore>, Double) {
    let store = fresh(cx);
    let double = Double::default();
    double.set_transcript(turn_4());
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(double.clone()))));
    act(&store, cx, |s, _| {
        s.connected = true;
        s.link = HarnessLink::Ready;
        s.epoch = 1;
        s.rpc_protocol = Some(4);
        s.session_protocols.agent_interrupt_protocol = Some(1);
        s.harness_methods = Some(["harness_interrupt_agent".to_string()].into_iter().collect());
        for id in [P, W] {
            s.tasks.insert(id.into(), TaskView { state: TaskState::Running, isolation: Some(Isolation::Kernel), ..view(id) });
        }
        s.logs.insert(P.into(), TaskLog { loaded: true, entries: turn_4(), ..Default::default() });
    });
    (store, double)
}

fn phase(store: &Entity<AgentsStore>, cx: &mut TestAppContext, k: &ChildKey) -> Option<StopPhase> {
    read(store, cx, |s| s.agent_stop(k).map(|r| r.phase))
}

fn running(store: &Entity<AgentsStore>, cx: &mut TestAppContext) -> Vec<(Option<u32>, String)> {
    read(store, cx, |s| {
        s.turn_children_of(P).into_iter().filter(|c| c.agent.status == AgentStatus::Run).map(|c| (c.turn, c.agent.id)).collect()
    })
}

/// « AC-27.1 · SC-027 : seul A s'arrête, après confirmation du moteur ; parent, B et C continuent »
#[gpui_kit::test]
fn ac_27_1_seul_l_enfant_vise_s_arrete(cx: &mut TestAppContext) {
    let (store, double) = ready(cx);
    // Les catégories : deux enfants du tour 4, un travailleur rattaché au parent.
    let (children, workers) = read(&store, cx, |s| (s.turn_children_of(P), s.workers_of(P)));
    assert_eq!(children.iter().map(|c| (c.turn, c.agent.id.as_str())).collect::<Vec<_>>(), [(Some(4), "d4-1"), (Some(4), "d4-2")]);
    assert_eq!(workers, [W.to_string()]);
    assert_eq!(read(&store, cx, |s| s.agent_stop_offer(&key(4, "d4-1"))), StopOffer::Ready);

    double.reply(json!({"status":"interrupted","reason":null}));
    act(&store, cx, |s, cx| s.stop_agent(&key(4, "d4-1"), cx)).expect("arrêt envoyé");
    // En vol : un second arrêt dans la même session est refusé, sans appel.
    assert_eq!(phase(&store, cx, &key(4, "d4-1")), Some(StopPhase::Sending));
    assert!(act(&store, cx, |s, cx| s.stop_agent(&key(4, "d4-2"), cx)).is_err());
    settle(&store, cx);

    // Les paramètres exacts, issus du même événement.
    assert_eq!(double.calls_to("harness_interrupt_agent"), [json!({"taskId":P,"expectedTurn":4,"agentId":"d4-1"})]);
    assert_eq!(phase(&store, cx, &key(4, "d4-1")), Some(StopPhase::Interrupted));
    // La liste est relue après l'arrêt ; le parent et le travailleur restent en cours.
    assert_eq!(double.calls_to("harness_transcript"), [json!({"taskId":P})]);
    double.no_global_stop();
    read(&store, cx, |s| {
        assert_eq!(s.tasks[P].state, TaskState::Running);
        assert_eq!(s.tasks[W].state, TaskState::Running);
        assert!(s.agent_stop(&key(4, "d4-2")).is_none(), "B n'est jamais visé");
    });
    assert!(running(&store, cx).contains(&(Some(4), "d4-2".into())), "B continue");

    // Pas de double effet : A confirmé interrompu n'est plus proposé, un rejeu ne part pas.
    assert!(matches!(read(&store, cx, |s| s.agent_stop_offer(&key(4, "d4-1"))), StopOffer::Unavailable(_)));
    assert!(act(&store, cx, |s, cx| s.stop_agent(&key(4, "d4-1"), cx)).is_err());
    settle(&store, cx);
    assert_eq!(double.calls_to("harness_interrupt_agent").len(), 1);
    // Le travailleur n'est jamais une cible de cette méthode.
    let worker = ChildKey { task_id: P.into(), turn: 4, agent_id: W.into() };
    assert!(act(&store, cx, |s, cx| s.stop_agent(&worker, cx)).is_err());
    let own = ChildKey { task_id: W.into(), turn: 4, agent_id: "d4-1".into() };
    assert!(act(&store, cx, |s, cx| s.stop_agent(&own, cx)).is_err());
    settle(&store, cx);
    assert_eq!(double.calls_to("harness_interrupt_agent").len(), 1);
    double.no_global_stop();
    // La ligne dit le résultat avec le nom et le tour de la cible.
    let line = read(&store, cx, |s| s.agent_stop_line(&key(4, "d4-1"))).expect("résultat");
    assert_eq!(line, "You stopped “Recherche” (turn 4). The session and the other subagents continue.");
    let fr = read(&store, cx, |s| inser_core::i18n::with_language(inser_core::i18n::Language::French, || s.agent_stop_line(&key(4, "d4-1"))));
    assert_eq!(fr.as_deref(), Some("Tu as arrêté « Recherche » (tour 4). La session et les autres sous-agents continuent."));
}

/// « AC-27.2 : A a fini, ou le tour 5 reprend son nom ou son id ; l'ancienne intention est sans
/// effet, la liste est relue et aucun autre enfant n'est visé »
#[gpui_kit::test]
fn ac_27_2_vue_ancienne_sans_effet(cx: &mut TestAppContext) {
    let (store, double) = ready(cx);
    // Recette : on arrête le second enfant au tour 4.
    double.reply(json!({"status":"interrupted","reason":null}));
    act(&store, cx, |s, cx| s.stop_agent(&key(4, "d4-2"), cx)).expect("arrêt envoyé");
    settle(&store, cx);
    assert_eq!(phase(&store, cx, &key(4, "d4-2")), Some(StopPhase::Interrupted));

    // A termine pendant que la vue montre encore « En cours ».
    let mut log = turn_4();
    log.push(step(6, 4, "d4-1", "finished", "Piste 1 écartée.", Some(true)));
    double.set_transcript(log.clone());
    act(&store, cx, |s, _| s.logs.get_mut(P).unwrap().entries = log.clone());
    assert!(act(&store, cx, |s, cx| s.stop_agent(&key(4, "d4-1"), cx)).is_err());
    settle(&store, cx);
    assert_eq!(phase(&store, cx, &key(4, "d4-1")), Some(StopPhase::Refused));
    assert_eq!(double.calls_to("harness_interrupt_agent").len(), 1, "aucun appel pour un enfant fini");
    assert_eq!(double.calls_to("harness_transcript").len(), 2, "la liste est relue");

    // Le journal du parent porte la fin de B arrêté. Tour 5 : un enfant reprend le nom
    // « Recherche » (autre id) et un autre l'id `d4-1`.
    let note = "[Stopped before its report (interrupted): its engine and its cell were stopped; only its last complete message is kept.]";
    log.extend([
        step(7, 4, "d4-2", "finished", note, Some(false)),
        entry(8, 5, Role::User, Block::text("Encore une fois.")),
        delegate(9, 5, "d5"),
        started(10, 5, "d5-1", "Recherche"),
        started(11, 5, "d4-1", "Recherche"),
    ]);
    double.set_transcript(log.clone());
    act(&store, cx, |s, _| s.logs.get_mut(P).unwrap().entries = log.clone());
    // Rejeu des anciennes intentions du tour 4, depuis une vue ancienne.
    for k in [key(4, "d4-1"), key(4, "d4-2")] {
        assert!(act(&store, cx, |s, cx| s.stop_agent(&k, cx)).is_err(), "{k:?}");
    }
    settle(&store, cx);
    assert_eq!(double.calls_to("harness_interrupt_agent").len(), 1, "aucun nouvel appel");
    assert_eq!(double.calls_to("harness_transcript").len(), 4, "chaque refus relit la liste");
    assert_eq!(phase(&store, cx, &key(4, "d4-2")), Some(StopPhase::Interrupted), "la preuve reçue reste");
    let line = read(&store, cx, |s| s.agent_stop_line(&key(4, "d4-1"))).unwrap();
    assert!(line.contains("turn 5") || line.contains("Turn 5"), "{line}");
    // Les enfants du tour 5 ne sont jamais visés par l'ancienne intention.
    read(&store, cx, |s| {
        assert!(s.agent_stop(&key(5, "d4-1")).is_none());
        assert!(s.agent_stop(&key(5, "d5-1")).is_none());
    });
    assert_eq!(running(&store, cx), [(Some(5), "d5-1".to_string()), (Some(5), "d4-1".to_string())]);

    // Fin concurrente que le transcript ne montre pas encore : le moteur répond `not_running`.
    assert_eq!(read(&store, cx, |s| s.agent_stop_offer(&key(5, "d5-1"))), StopOffer::Ready);
    double.reply(json!({"status":"not_running","reason":"agent finished"}));
    act(&store, cx, |s, cx| s.stop_agent(&key(5, "d5-1"), cx)).expect("arrêt envoyé");
    settle(&store, cx);
    assert_eq!(double.calls_to("harness_interrupt_agent")[1], json!({"taskId":P,"expectedTurn":5,"agentId":"d5-1"}));
    assert_eq!(phase(&store, cx, &key(5, "d5-1")), Some(StopPhase::NotRunning));
    assert_eq!(double.calls_to("harness_transcript").len(), 5, "not_running impose de relire la liste");
    double.no_global_stop();
}

/// « AC-27.3 : refus du moteur, réponse perdue, lien coupé ; résultat réel ou inconnu visible,
/// aucun arrêt du parent en repli, preuves gardées, vérification après reprise »
#[gpui_kit::test]
fn ac_27_3_refus_perte_et_reprise(cx: &mut TestAppContext) {
    let (store, double) = ready(cx);
    let evidence = read(&store, cx, |s| agent_steps(&s.logs[P].entries, "d4-1"));
    assert!(!evidence.is_empty());

    // Le moteur ne sait pas arrêter un seul enfant : la commande est retirée pour ce lien.
    double.reply(json!({"status":"unsupported","reason":"engine not isolated"}));
    act(&store, cx, |s, cx| s.stop_agent(&key(4, "d4-1"), cx)).expect("arrêt envoyé");
    settle(&store, cx);
    assert_eq!(phase(&store, cx, &key(4, "d4-1")), Some(StopPhase::Unsupported));
    assert_eq!(read(&store, cx, |s| s.agent_stop_offer(&key(4, "d4-2"))), StopOffer::Absent);
    assert!(act(&store, cx, |s, cx| s.stop_agent(&key(4, "d4-2"), cx)).is_err());
    settle(&store, cx);
    assert_eq!(double.calls_to("harness_interrupt_agent").len(), 1);
    double.no_global_stop();
    assert_eq!(read(&store, cx, |s| s.tasks[P].state), TaskState::Running);

    // Nouveau lien (le moteur a changé) : la réponse se perd, l'effet est inconnu, pas de rejeu.
    act(&store, cx, |s, _| s.epoch = 2);
    assert_eq!(read(&store, cx, |s| s.agent_stop_offer(&key(4, "d4-2"))), StopOffer::Ready);
    double.fail("connexion réinitialisée");
    act(&store, cx, |s, cx| s.stop_agent(&key(4, "d4-2"), cx)).expect("arrêt envoyé");
    settle(&store, cx);
    assert_eq!(phase(&store, cx, &key(4, "d4-2")), Some(StopPhase::Unknown));
    assert!(matches!(read(&store, cx, |s| s.agent_stop_offer(&key(4, "d4-2"))), StopOffer::Unavailable(_)));
    assert!(act(&store, cx, |s, cx| s.stop_agent(&key(4, "d4-2"), cx)).is_err(), "aucun rejeu à l'aveugle");
    settle(&store, cx);
    assert_eq!(double.calls_to("harness_interrupt_agent").len(), 2);

    // Le lien tombe pendant l'envoi d'un arrêt de A : inconnu, jamais un arrêt du parent.
    let tx = double.later();
    act(&store, cx, |s, cx| s.stop_agent(&key(4, "d4-1"), cx)).expect("arrêt envoyé");
    settle(&store, cx);
    act(&store, cx, |s, _| {
        s.connected = false;
        s.link = HarnessLink::Lost { reason: "harness arrêté".into(), attempts: None };
    });
    assert_eq!(phase(&store, cx, &key(4, "d4-1")), Some(StopPhase::Unknown));
    assert_eq!(read(&store, cx, |s| s.agent_stop_offer(&key(4, "d4-1"))), StopOffer::Absent);
    let unknown = read(&store, cx, |s| s.agent_stop_line(&key(4, "d4-1"))).unwrap();
    assert!(unknown.contains("unknown") || unknown.contains("unconfirmed"), "{unknown}");
    // Les preuves déjà reçues restent lisibles.
    assert_eq!(read(&store, cx, |s| agent_steps(&s.logs[P].entries, "d4-1")), evidence);

    // Reprise : nouveau lien, journal relu. A tourne encore : on peut décider à nouveau ;
    // la réponse tardive de l'ancien lien dit le résultat réel.
    act(&store, cx, |s, _| {
        s.connected = true;
        s.link = HarnessLink::Ready;
        s.epoch = 3;
    });
    let verified = read(&store, cx, |s| s.agent_stop_line(&key(4, "d4-1"))).unwrap();
    assert!(verified.contains("still") || verified.contains("encore"), "{verified}");
    tx.send(Ok(json!({"status":"interrupted","reason":null}))).unwrap();
    settle(&store, cx);
    assert_eq!(phase(&store, cx, &key(4, "d4-1")), Some(StopPhase::Interrupted));
    assert_eq!(double.calls_to("harness_interrupt_agent").len(), 3, "une émission par décision");
    double.no_global_stop();
    assert_eq!(read(&store, cx, |s| s.tasks[P].state), TaskState::Running);
}

/// « SC-027 : capacité absente, Bash, ancien protocole, identité invalide : rien ne part »
#[gpui_kit::test]
fn sc_027_refus_sans_appel(cx: &mut TestAppContext) {
    let (store, double) = ready(cx);
    let refused = |store: &Entity<AgentsStore>, cx: &mut TestAppContext, k: ChildKey| {
        assert!(act(store, cx, |s, cx| s.stop_agent(&k, cx)).is_err(), "{k:?}");
    };
    act(&store, cx, |s, _| s.harness_methods = Some(Default::default()));
    assert_eq!(read(&store, cx, |s| s.agent_stop_offer(&key(4, "d4-1"))), StopOffer::Absent);
    refused(&store, cx, key(4, "d4-1"));
    act(&store, cx, |s, _| {
        s.harness_methods = Some(["harness_interrupt_agent".to_string()].into_iter().collect());
        s.session_protocols.agent_interrupt_protocol = Some(2);
    });
    refused(&store, cx, key(4, "d4-1"));
    // Un Bash sans l'annonce, même si le Kernel des réglages sert la méthode.
    act(&store, cx, |s, _| {
        s.session_protocols.agent_interrupt_protocol = None;
        s.bash = true;
    });
    assert_eq!(read(&store, cx, |s| s.agent_stop_offer(&key(4, "d4-1"))), StopOffer::Absent);
    refused(&store, cx, key(4, "d4-1"));
    act(&store, cx, |s, _| {
        s.session_protocols.agent_interrupt_protocol = Some(1);
        s.bash = false;
        s.rpc_protocol = Some(2);
    });
    refused(&store, cx, key(4, "d4-1"));
    act(&store, cx, |s, _| s.rpc_protocol = Some(4));
    // Identités hors contrat : tour nul, id vide, trop long, avec un caractère nul.
    for k in [key(0, "d4-1"), key(4, ""), key(4, &"a".repeat(1025)), key(4, "d4\u{0}1")] {
        refused(&store, cx, k);
    }
    // Un tour qui n'est pas celui observé : refusé avant tout appel.
    refused(&store, cx, key(3, "d4-1"));
    // Le parent qui n'est plus en cours : aucun tour actif, rien ne part.
    act(&store, cx, |s, _| s.tasks.get_mut(P).unwrap().state = TaskState::Idle);
    refused(&store, cx, key(4, "d4-1"));
    settle(&store, cx);
    assert!(double.calls_to("harness_interrupt_agent").is_empty());
    double.no_global_stop();
    // Le client refuse aussi, sans appel, une identité hors contrat.
    let client = HarnessClient::new(double.clone());
    for (turn, id) in [(0, "a"), (4, ""), (4, "a\u{0}"), (4, &*"é".repeat(513))] {
        let call = InterruptAgent { task_id: P.into(), expected_turn: turn, agent_id: id.into() };
        assert!(futures::executor::block_on(client.interrupt_agent(call)).is_err());
    }
    let call = InterruptAgent { task_id: String::new(), expected_turn: 4, agent_id: "a".into() };
    assert!(futures::executor::block_on(client.interrupt_agent(call)).is_err());
    assert!(double.calls_to("harness_interrupt_agent").is_empty());
}

/// Bash (`agentInterruptProtocol` 1) arrête seul un enfant que `delegate` a lancé. Celui que le moteur
/// conduit lui-même le dit sans appel, et un `unsupported` ne ferme pas la commande aux autres.
#[gpui_kit::test]
fn bash_arrete_un_enfant_de_delegate_et_explique_les_autres(cx: &mut TestAppContext) {
    let (store, double) = ready(cx);
    let entries = vec![
        entry(1, 4, Role::User, Block::text("Compare les deux pistes.")),
        entry(2, 4, Role::Assistant, Block::ToolUse {
            id: "agents-4-1".into(), name: "delegate".into(), executor: Executor::Harness,
            input: json!({ "agents": [{ "title": "Piste A" }, { "title": "Piste B" }, { "title": "Piste C" }] }),
        }),
        started(3, 4, "agents-4-1-1", "Piste A"),
        started(4, 4, "agents-4-1-2", "Piste B"),
        started(5, 4, "agents-4-1-3", "Piste C"),
        // Lancé par le moteur : la même entrée, sans liste d'agents.
        delegate(6, 4, "agents-4-2"),
        started(7, 4, "agents-4-2-1", "Exploration"),
    ];
    double.set_transcript(entries.clone());
    act(&store, cx, |s, _| {
        s.bash = true;
        s.harness_methods = None;
        s.tasks.get_mut(P).unwrap().isolation = None;
        s.logs.insert(P.into(), TaskLog { loaded: true, entries, ..Default::default() });
    });
    let offer = |cx: &mut TestAppContext, id: &str| read(&store, cx, |s| s.agent_stop_offer(&key(4, id)));
    assert_eq!(offer(cx, "agents-4-1-1"), StopOffer::Ready);
    assert!(matches!(offer(cx, "agents-4-2-1"), StopOffer::Unavailable(why) if why.contains("runs this subagent itself")));
    assert!(act(&store, cx, |s, cx| s.stop_agent(&key(4, "agents-4-2-1"), cx)).is_err());

    double.reply(json!({"status":"interrupted","reason":null}));
    act(&store, cx, |s, cx| s.stop_agent(&key(4, "agents-4-1-1"), cx)).expect("arrêt envoyé");
    settle(&store, cx);
    assert_eq!(phase(&store, cx, &key(4, "agents-4-1-1")), Some(StopPhase::Interrupted));
    assert_eq!(double.calls_to("harness_interrupt_agent"), [json!({"taskId":P,"expectedTurn":4,"agentId":"agents-4-1-1"})]);

    double.reply(json!({"status":"unsupported","reason":"its engine runs this subagent itself"}));
    act(&store, cx, |s, cx| s.stop_agent(&key(4, "agents-4-1-2"), cx)).expect("arrêt envoyé");
    settle(&store, cx);
    assert!(matches!(offer(cx, "agents-4-1-2"), StopOffer::Unavailable(_)), "pas redemandé pour lui");
    assert_eq!(offer(cx, "agents-4-1-3"), StopOffer::Ready, "les autres gardent leur commande");
    double.no_global_stop();
}

#[gpui_kit::test]
fn us27_verifier_isolation_par_session_avant_arret(cx: &mut TestAppContext) {
    let (store, double) = ready(cx);
    for isolation in [None, Some(Isolation::Native), Some(Isolation::Bash)] {
        act(&store, cx, |s, _| s.tasks.get_mut(P).unwrap().isolation = isolation);
        assert!(act(&store, cx, |s, cx| s.stop_agent(&key(4, "d4-1"), cx)).is_err());
    }
    settle(&store, cx);
    assert!(double.calls_to("harness_interrupt_agent").is_empty());
    double.no_global_stop();
}

#[test]
fn us27_retour_tardif_du_premier_tour_ne_termine_pas_le_second() {
    let entries = vec![
        started(1, 3, "d-1", "Premier"),
        started(2, 4, "d-1", "Second"),
        step(3, 3, "d-1", "finished", "Ancien résultat", Some(true)),
    ];
    let children = turn_children(&entries, true);
    assert_eq!(children.len(), 2);
    assert_eq!(children[1].agent.status, AgentStatus::Run);
    assert_eq!(children[0].agent.status, AgentStatus::Done);
}

#[gpui_kit::test]
fn us27_purge_des_arrets_a_la_bascule_de_profil(cx: &mut TestAppContext) {
    let (store, double) = ready(cx);
    let tx = double.later();
    act(&store, cx, |s, cx| {
        s.select_child_profile();
        s.stop_agent(&key(4, "d4-1"), cx).unwrap();
    });
    settle(&store, cx);
    act(&store, cx, |s, _| {
        s.rpc_protocol = Some(2);
        s.select_child_profile();
        s.rpc_protocol = Some(4);
        s.select_child_profile();
    });
    tx.send(Ok(json!({"status":"interrupted","reason":null}))).unwrap();
    settle(&store, cx);
    assert_eq!(phase(&store, cx, &key(4, "d4-1")), None);
    assert_eq!(double.calls_to("harness_interrupt_agent").len(), 1);
    double.no_global_stop();
}

#[test]
fn us27_meme_appel_deux_tours_chaque_fiche_garde_son_propre_resultat() {
    let entries = vec![
        delegate(1, 3, "d"),
        started(2, 3, "d-1", "Premier"),
        step(3, 3, "d-1", "finished", "Ancien résultat", Some(true)),
        delegate(4, 4, "d"),
        started(5, 4, "d-1", "Second"),
        step(6, 4, "d-1", "message", "En cours", None),
    ];
    let groups = delegate_groups(&entries, true);
    assert_eq!(groups["d"].len(), 2);
    assert_eq!(groups["d"][0].title, "Premier");
    assert_eq!(groups["d"][1].status, AgentStatus::Run);
    let third = turn_agent_steps(&entries, "d-1", Some(3));
    let fourth = turn_agent_steps(&entries, "d-1", Some(4));
    assert_eq!(third.last().unwrap().text, "Ancien résultat");
    assert!(!fourth.iter().any(|step| step.text == "Ancien résultat"));
}
