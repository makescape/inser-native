//! La pile des moteurs et les enfants en cours dans la liste : logique, puis cartes (Classique)
//! et lignes (arbre de Studio) rendues en mémoire.

use inser_agents::inbox::Shelf;
use inser_agents::session_list::Grouping;
use super::*;

use inser_agents::harness::{Block, Executor, Role};
use inser_core::i18n::{Language, with_language};

const ID: &str = "desk-1795940000000-bbbbbb";

fn entry(seq: i64, turn: Option<i64>, role: Role, content: Vec<Block>) -> Entry {
    Entry { v: 1, seq, ts_ms: seq * 100, turn, role, message: None, content, origin: None }
}

fn delegate(seq: i64, turn: i64, call: &str) -> Entry {
    let block = Block::ToolUse { id: call.into(), name: "delegate".into(), input: serde_json::json!({}), executor: Executor::Harness };
    entry(seq, Some(turn), Role::Assistant, vec![block])
}

fn step(seq: i64, turn: i64, id: &str, step: &str, engine: Option<&str>, title: Option<&str>, ok: Option<bool>) -> Entry {
    let block = Block::Agent {
        agent_id: id.into(),
        step: step.into(),
        engine: engine.map(Into::into),
        agent: None,
        title: title.map(Into::into),
        text: None,
        ok,
    };
    entry(seq, Some(turn), Role::System, vec![block])
}

fn started(seq: i64, turn: i64, id: &str, engine: &str, title: &str) -> Entry {
    step(seq, turn, id, "started", Some(engine), Some(title), None)
}

fn finished(seq: i64, turn: i64, id: &str, ok: bool) -> Entry {
    step(seq, turn, id, "finished", None, None, Some(ok))
}

fn said(seq: i64, turn: i64, text: &str) -> Entry {
    entry(seq, Some(turn), Role::Assistant, vec![Block::Text { text: text.into() }])
}

/// Le fil du complément : un parent Codex, au tour 1, Codex/Lecture, Claude/Synthèse et un
/// second Claude/Synthèse homonyme, tous en cours.
fn mixed() -> Vec<Entry> {
    vec![
        said(1, 1, "Je délègue."),
        delegate(2, 1, "d1"),
        started(3, 1, "d1-1", "codex", "Lecture"),
        started(4, 1, "d1-2", "claude", "Synthèse"),
        started(5, 1, "d1-3", "claude", "Synthèse"),
    ]
}

fn stack(entries: &[Entry], busy: bool) -> Option<EngineStack> {
    engine_stack("codex", &crew(ID, entries, busy), |_| false)
}

// ---------- logique ----------

#[test]
fn parent_seul_garde_son_icone() {
    // Aucun enfant, ou un simple texte qui nomme d'autres moteurs : rien n'est inventé.
    let alone = vec![said(1, 1, "Demande à Claude et à OpenCode de relire.")];
    assert_eq!(crew(ID, &alone, true).children, vec![]);
    assert_eq!(stack(&alone, true), None);
    assert_eq!(stack(&[], true), None);
}

#[test]
fn plusieurs_moteurs_principal_devant_et_enfants_en_cours() {
    let s = stack(&mixed(), true).expect("pile");
    assert_eq!(s.children, ["codex", "claude"]);
    assert_eq!(s.shown(), ["codex", "claude"]);
    assert_eq!((s.running, s.overflow()), (3, 0));
    assert_eq!(
        s.spoken(),
        "Main engine: Codex · Subagent engines: Codex, Claude Code · 3 subagents in progress"
    );
    assert_eq!(s.running_text().as_deref(), Some("3 subagents in progress"));
    with_language(Language::French, || {
        assert_eq!(
            s.spoken(),
            "Moteur principal : Codex · Moteurs des sous-agents : Codex, Claude Code · 3 sous-agents en cours"
        );
    });
}

#[test]
fn un_seul_moteur_reste_une_icone() {
    let e = vec![delegate(1, 1, "d1"), started(2, 1, "d1-1", "codex", "Lecture")];
    let s = stack(&e, true).unwrap();
    assert_eq!(s.shown(), ["codex"]);
    assert_eq!(s.spoken(), "Main engine: Codex · Subagent engines: Codex · 1 subagent in progress");
    with_language(Language::French, || assert_eq!(s.running_text().as_deref(), Some("1 sous-agent en cours")));
}

#[test]
fn trois_logos_au_plus_et_l_excedent_est_dit() {
    let mut e = vec![delegate(1, 1, "d1")];
    for (i, engine) in ["claude", "opencode", "grok", "gemini", "claude"].iter().enumerate() {
        e.push(started(2 + i as i64, 1, &format!("d1-{}", i + 1), engine, "T"));
    }
    let s = stack(&e, true).unwrap();
    assert_eq!(s.shown(), ["codex", "claude", "opencode"]);
    assert_eq!(s.overflow(), 2);
    assert!(s.spoken().ends_with("5 subagents in progress · 2 more engines not shown"), "{}", s.spoken());
    with_language(Language::French, || assert!(s.spoken().ends_with("2 autres moteurs non affichés"), "{}", s.spoken()));
    // Un seul excédent : Claude, OpenCode et Grok.
    let s = stack(&e[..4], true).unwrap();
    assert_eq!(s.overflow(), 1);
    assert!(s.spoken().ends_with("1 more engine not shown"));
}

#[test]
fn termines_echoues_et_interrompus_ne_comptent_pas() {
    let mut e = mixed();
    e.push(finished(6, 1, "d1-1", true));
    e.push(finished(7, 1, "d1-2", false));
    let c = crew(ID, &e, true);
    let s = engine_stack("codex", &c, |_| false).unwrap();
    assert_eq!(s.running, 1);
    // L'arrêt ciblé confirmé du dernier : plus aucun en cours, pas de 0 affiché.
    let s = engine_stack("codex", &c, |child| child.agent_id == "d1-3" && child.turn == Some(1)).unwrap();
    assert_eq!(s.running, 0);
    assert_eq!(s.running_text(), None);
    assert_eq!(s.children, ["codex", "claude"]);
    assert!(!s.spoken().contains("progress"));
}

#[test]
fn au_repos_le_dernier_tour_reste_sans_decompte() {
    let s = stack(&mixed(), false).unwrap();
    assert_eq!((s.running, s.shown()), (0, vec!["codex", "claude"]));
    assert_eq!(s.spoken(), "Main engine: Codex · Subagent engines: Codex, Claude Code");
}

#[test]
fn un_nouveau_tour_sans_enfant_ne_garde_rien_du_precedent() {
    let mut e = mixed();
    e.push(said(6, 2, "Tour suivant, sans délégation."));
    assert_eq!(crew(ID, &e, true), Crew { turn: Some(2), children: vec![] });
    assert_eq!(stack(&e, true), None);
    // Un retour tardif du tour 1 n'y entre pas non plus.
    e.push(finished(7, 1, "d1-2", true));
    e.push(started(8, 1, "d1-4", "opencode", "Tardif"));
    assert_eq!(stack(&e, true), None);
    // Un enfant du tour 2 : seul son moteur compte.
    e.push(delegate(9, 2, "d2"));
    e.push(started(10, 2, "d2-1", "grok", "Revue"));
    let s = stack(&e, true).unwrap();
    assert_eq!((s.children.clone(), s.running), (vec!["grok".to_string()], 1));
}

#[test]
fn un_double_depart_ne_compte_qu_une_fois() {
    let mut e = mixed();
    // Le même départ relivré, puis rangé sous un second appel du même tour.
    e.push(started(6, 1, "d1-2", "claude", "Synthèse"));
    e.push(delegate(7, 1, "d9"));
    e.push(step(8, 1, "x", "started", Some("opencode"), Some("Hors appel"), None));
    e.push(step(9, 1, "x", "started", Some("opencode"), Some("Hors appel"), None));
    let c = crew(ID, &e, true);
    let ids: Vec<_> = c.children.iter().map(|c| c.identity.agent_id.as_str()).collect();
    assert_eq!(ids, ["d1-1", "d1-2", "d1-3", "x"]);
    let s = engine_stack("codex", &c, |_| false).unwrap();
    assert_eq!((s.running, s.children.clone()), (4, vec!["codex".into(), "claude".into(), "opencode".into()]));
}

#[test]
fn un_moteur_que_l_hote_n_a_pas_donne_n_est_pas_affiche() {
    // Sans moteur au départ, la dérivation suppose « claude » : la liste ne le montre pas.
    let e = vec![delegate(1, 1, "d1"), step(2, 1, "d1-1", "started", None, Some("Sans moteur"), None)];
    let c = crew(ID, &e, true);
    assert_eq!(c.children[0].engine, None);
    let s = engine_stack("codex", &c, |_| false).unwrap();
    assert_eq!((s.children.clone(), s.running, s.shown()), (vec![], 1, vec!["codex"]));
    assert_eq!(s.spoken(), "Main engine: Codex · 1 subagent in progress");
    // Au repos, plus rien à dire : l'icône seule.
    assert_eq!(engine_stack("codex", &crew(ID, &e, false), |_| false), None);
    // L'étape de l'hôte qui le donne l'atteste.
    let mut given = e.clone();
    given.push(step(3, 1, "d1-1", "message", Some("opencode"), None, None));
    assert_eq!(engine_stack("codex", &crew(ID, &given, true), |_| false).unwrap().children, ["opencode"]);
}

#[test]
fn sans_tour_connu_rien_n_est_deduit() {
    let mut e = mixed();
    for x in &mut e {
        x.turn = None;
    }
    assert_eq!(stack(&e, true), None);
}

#[test]
fn le_principal_claude_bash_n_est_pas_double() {
    let e = vec![delegate(1, 1, "d1"), started(2, 1, "d1-1", "claude", "A"), started(3, 1, "d1-2", "codex", "B")];
    let s = engine_stack("claude-bash", &crew(ID, &e, true), |_| false).unwrap();
    assert_eq!(s.shown(), ["claude-bash", "codex"]);
}

// ---------- rendu en mémoire ----------

use gpui_kit::{AppContext as _, Entity, TestAppContext, WindowOptions};
use inser_agents::store::{HarnessLink, View};

use crate::session_list::SessionList;

fn window(cx: &mut TestAppContext, studio: Option<Grouping>) -> (gpui_kit::AnyWindowHandle, Entity<SessionList>, Entity<AgentsStore>, inser_agents::harness::mock::MockHarness) {
    use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}};
    let mock = MockHarness::new(MockOptions::instant());
    let (window, list, store) = open(cx, studio, HarnessClient::new(mock.clone()));
    (window, list, store, mock)
}

fn open(cx: &mut TestAppContext, studio: Option<Grouping>, client: inser_agents::harness::HarnessClient) -> (gpui_kit::AnyWindowHandle, Entity<SessionList>, Entity<AgentsStore>) {
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::set_harness_client;
    use inser_agents::persist::{Storage, set_storage};
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        if studio.is_some() {
            inser_ui::appearance::set(cx, |a| a.template = inser_ui::tokens::Template::Studio);
        }
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(client));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.bash = true;
            s.rpc_protocol = Some(4);
            s.link = HarnessLink::Ready;
            s.view = View::Sessions;
            s.session_grouping = studio.unwrap_or_default();
            // Au travail puis finie : la session reste à l'écran, en carte.
            s.open_shelves = Shelf::TITLED.to_vec();
            s.catalog.insert(ID.into(), inser_agents::catalog::CatalogEntry { kept: Some(inser_agents::now_ms()), ..Default::default() });
            s.tasks.insert(ID.into(), serde_json::from_value(serde_json::json!({
                "taskId": ID, "repo": "/distant/projet", "engine": "codex", "state": "running"
            })).unwrap());
            s
        });
        AgentsStore::set_global(cx, store.clone());
        let (window, list) = gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| cx.new(|cx| SessionList::new(w, cx))).unwrap();
        (window, list, store)
    })
}

fn set_log(store: &Entity<AgentsStore>, entries: Vec<Entry>, state: TaskState, cx: &mut TestAppContext) {
    store.update(cx, |s, cx| {
        s.logs.entry(ID.into()).or_default().entries = entries;
        if let Some(task) = s.tasks.get_mut(ID) {
            task.state = state;
        }
        cx.notify();
    });
}

/// Ce que montre la session : nom accessible de la pile, décompte, description de la carte.
fn seen(window: gpui_kit::AnyWindowHandle, cx: &mut TestAppContext) -> (Option<String>, Option<String>, String) {
    use gpui_kit::test::TestWindowExt as _;
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let label = |id: String| w.try_find(SharedString::from(id)).and_then(|n| n.label().map(str::to_string));
        let card = w.find(SharedString::from(format!("agents-session-card-{ID}")));
        (
            label(format!("agents-session-engines-{ID}")),
            label(format!("agents-session-children-running-{ID}")),
            card.description().unwrap_or_default().to_string(),
        )
    })
    .unwrap()
}

/// Parent seul, plusieurs moteurs, retour au repos, puis tour suivant sans enfant : sur les
/// cartes de Classique, celles de Studio et les lignes de son arbre.
fn parcours(cx: &mut TestAppContext, studio: Option<Grouping>) {
    let (window, list, store, mock) = window(cx, studio);
    // Parent seul : l'icône de la session, sans pile ni décompte.
    set_log(&store, vec![said(1, 1, "Bonjour, demande à Claude.")], TaskState::Running, cx);
    let (engines, running, description) = seen(window, cx);
    assert_eq!((engines, running), (None, None));
    assert!(!description.contains("Subagent"), "{description}");

    // Plusieurs moteurs, trois enfants en cours.
    set_log(&store, mixed(), TaskState::Running, cx);
    let spoken = "Main engine: Codex · Subagent engines: Codex, Claude Code · 3 subagents in progress";
    let (engines, running, description) = seen(window, cx);
    assert_eq!(engines.as_deref(), Some(spoken));
    assert_eq!(running.as_deref(), Some("3 subagents in progress"));
    assert!(description.ends_with(spoken), "{description}");

    // Une frame de plus ne relit pas le journal.
    let reads = list.read_with(cx, |l, _| l.crews.reads());
    seen(window, cx);
    seen(window, cx);
    assert_eq!(list.read_with(cx, |l, _| l.crews.reads()), reads);

    // Un enfant fini : le décompte suit, la pile reste.
    let mut e = mixed();
    e.push(finished(6, 1, "d1-1", true));
    set_log(&store, e.clone(), TaskState::Running, cx);
    assert_eq!(seen(window, cx).1.as_deref(), Some("2 subagents in progress"));

    // Au repos : les moteurs du dernier tour, plus de décompte.
    set_log(&store, e.clone(), TaskState::Idle, cx);
    let (engines, running, _) = seen(window, cx);
    assert_eq!(engines.as_deref(), Some("Main engine: Codex · Subagent engines: Codex, Claude Code"));
    assert_eq!(running, None);

    // Tour suivant sans enfant : rien ne fuit du tour 1.
    e.push(said(7, 2, "Et maintenant ?"));
    set_log(&store, e, TaskState::Running, cx);
    assert_eq!(seen(window, cx), (None, None, seen(window, cx).2));
    assert_eq!(seen(window, cx).0, None);

    // Le clic sur la pile reste celui de la carte : il ouvre la session, sans rien envoyer.
    set_log(&store, mixed(), TaskState::Running, cx);
    seen(window, cx);
    cx.update_window(window, |_, w, cx| {
        use gpui_kit::test::TestWindowExt as _;
        w.click(SharedString::from(format!("agents-session-engines-{ID}")), cx);
    })
    .unwrap();
    assert!(store.read_with(cx, |s, _| s.shown_panes().iter().any(|p| p == ID)));
    for method in ["harness_send", "harness_start", "harness_interrupt_agent"] {
        assert!(mock.calls_to(method).is_empty(), "{method}");
    }
}

#[gpui_kit::test]
fn cartes_de_classique(cx: &mut TestAppContext) {
    parcours(cx, None);
}

#[gpui_kit::test]
fn lignes_de_l_arbre_de_studio(cx: &mut TestAppContext) {
    parcours(cx, Some(Grouping::Project));
}

#[gpui_kit::test]
fn cartes_de_studio(cx: &mut TestAppContext) {
    parcours(cx, Some(Grouping::Inbox));
}

/// Un harness qui confirme l'arrêt d'un seul enfant et relit le même journal.
#[derive(Clone, Default)]
struct Double {
    calls: std::sync::Arc<std::sync::Mutex<Vec<(String, serde_json::Value)>>>,
}

impl Double {
    fn calls_to(&self, method: &str) -> Vec<serde_json::Value> {
        self.calls.lock().unwrap().iter().filter(|(m, _)| m == method).map(|(_, p)| p.clone()).collect()
    }
}

impl inser_agents::harness::HarnessTransport for Double {
    fn call(&self, method: &str, params: serde_json::Value) -> inser_agents::harness::HarnessFuture<serde_json::Value> {
        use futures::FutureExt as _;
        let ours = params["taskId"] == ID;
        self.calls.lock().unwrap().push((method.to_string(), params));
        let reply = match method {
            "harness_interrupt_agent" => Ok(serde_json::json!({"status": "interrupted", "reason": null})),
            "harness_transcript" if ours => Ok(serde_json::to_value(mixed()).unwrap()),
            "harness_transcript" => Ok(serde_json::json!([])),
            _ => Err(format!("méthode inattendue : {method}")),
        };
        futures::future::ready(reply).boxed()
    }

    fn subscribe(&self, _: inser_agents::harness::EventSink) -> inser_agents::harness::HarnessFuture<inser_agents::harness::Subscription> {
        use futures::FutureExt as _;
        futures::future::ready(Err("aucun abonnement".into())).boxed()
    }
}

/// L'arrêt ciblé confirmé d'un enfant retire celui-ci du décompte, sans relire le journal ni
/// toucher au parent ; la pile garde ses moteurs.
#[gpui_kit::test]
fn un_enfant_interrompu_quitte_le_decompte(cx: &mut TestAppContext) {
    use inser_agents::thread::agents::ChildKey;
    let double = Double::default();
    let (window, list, store) = open(cx, None, inser_agents::harness::HarnessClient::new(double.clone()));
    store.update(cx, |s, _| {
        // Bash n'offre pas l'arrêt d'un seul enfant : un profil Kernel ici.
        s.bash = false;
        s.connected = true;
        s.epoch = 1;
        s.session_protocols.agent_interrupt_protocol = Some(1);
        s.harness_methods = Some(["harness_interrupt_agent".to_string()].into_iter().collect());
        s.liveness_ms = None;
        if let Some(task) = s.tasks.get_mut(ID) {
            task.isolation = Some(inser_agents::harness::Isolation::Kernel);
        }
    });
    set_log(&store, mixed(), TaskState::Running, cx);
    assert_eq!(seen(window, cx).1.as_deref(), Some("3 subagents in progress"));
    let reads = list.read_with(cx, |l, _| l.crews.reads());
    let key = ChildKey { task_id: ID.into(), turn: 1, agent_id: "d1-3".into() };
    assert!(store.update(cx, |s, cx| s.stop_agent(&key, cx)).is_ok());
    cx.run_until_parked();
    let (engines, running, _) = seen(window, cx);
    assert_eq!(running.as_deref(), Some("2 subagents in progress"));
    assert_eq!(engines.as_deref(), Some("Main engine: Codex · Subagent engines: Codex, Claude Code · 2 subagents in progress"));
    assert_eq!(list.read_with(cx, |l, _| l.crews.reads()), reads, "même journal : aucune relecture");
    assert_eq!(double.calls_to("harness_interrupt_agent"), [serde_json::json!({"taskId": ID, "expectedTurn": 1, "agentId": "d1-3"})]);
    for method in ["harness_interrupt", "harness_stop", "harness_close", "harness_send"] {
        assert!(double.calls_to(method).is_empty(), "{method}");
    }
    store.read_with(cx, |s, _| assert_eq!(s.tasks[ID].state, TaskState::Running, "le parent continue"));
}

#[gpui_kit::test]
fn transcript_absent_rien_n_est_affiche(cx: &mut TestAppContext) {
    let (window, list, _store, _mock) = window(cx, None);
    assert_eq!(seen(window, cx), (None, None, seen(window, cx).2));
    assert_eq!(list.read_with(cx, |l, _| l.crews.reads()), 0);
}

#[test]
fn crew_reuse_does_not_inherit_the_previous_reported_engine() {
    let events = vec![
        delegate(1, 1, "d1"),
        started(2, 1, "d1-1", "claude", "Ancien"),
        finished(3, 1, "d1-1", true),
        step(4, 1, "d1-1", "started", None, Some("Nouveau"), None),
    ];
    let current = stack(&events, true).unwrap();
    assert_eq!(current.running, 1);
    assert_eq!(current.shown(), ["codex"]);
}

#[gpui_kit::test]
fn crew_profile_reload_with_equal_sequences_discards_cached_engines(cx: &mut TestAppContext) {
    let (window, _, store, _) = window(cx, None);
    let entries = |engine| vec![delegate(1, 1, "d1"), started(2, 1, "d1-1", engine, "Lecture")];
    set_log(&store, entries("claude"), TaskState::Running, cx);
    assert!(seen(window, cx).0.unwrap().contains("Claude Code"));
    store.update(cx, |s, _| s.epoch += 1);
    set_log(&store, entries("codex"), TaskState::Running, cx);
    assert!(!seen(window, cx).0.unwrap().contains("Claude Code"));
}
