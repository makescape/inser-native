//! Lot 05 · fixture rendable et tests rendus : plusieurs sous-agents de moteurs différents dans
//! un même fil. Aucun fournisseur, aucun réseau : le harness simulé instantané, un journal posé
//! dans le store et une table de faits de test (modèle, hôte) à la place d'une source réelle.
//!
//! Référence 1 : le parent poursuit pendant qu'un enfant travaille sur un autre hôte (ligne
//! compacte `agent-d6-1`). Référence 2 : deux enfants homonymes de moteurs et modèles différents
//! dans un même appel et un même tour (groupe repliable `agents-8:0`).

use std::sync::{Arc, Mutex};

use futures::FutureExt as _;
use gpui_kit::{App, AppContext as _, Bounds, Entity, SharedString, WindowBounds, WindowOptions, px, size, test::TestWindowExt as _};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{
    Block, Entry, EventSink, Executor, HarnessClient, HarnessFuture, HarnessTransport, Role, Subscription as HarnessSubscription,
    mock::{MockHarness, MockOptions},
    set_harness_client,
};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::review::tabs::{ReviewTab, ReviewTabs, active_tab};
use inser_agents::store::{AgentsStore, HarnessLink, TaskLog};
use inser_agents::thread::agents::{ChildDestination, ChildFacts, ChildKey, CohortKey, FactOrigin, FactsTable, set_child_facts_source};
use inser_core::i18n::{Language, with_language};
use serde_json::{Value, json};

use super::AgentsTab;

pub const ID: &str = "desk-1795940000000-cohorte";

fn entry(seq: i64, turn: i64, role: Role, block: Block) -> Entry {
    Entry { v: 1, seq, ts_ms: seq * 1000, turn: Some(turn), role, message: None, content: vec![block], origin: None }
}

fn delegate(seq: i64, turn: i64, call: &str) -> Entry {
    entry(seq, turn, Role::Assistant, Block::ToolUse { id: call.into(), name: "delegate".into(), input: json!({}), executor: Executor::Harness })
}

// Fabrique de test qui pose un à un les champs d'une entrée enfant : ses appels se lisent en table, une structure les alourdirait.
#[allow(clippy::too_many_arguments)]
fn child(seq: i64, turn: i64, id: &str, step: &str, engine: Option<&str>, title: Option<&str>, text: &str, ok: Option<bool>) -> Entry {
    let block = Block::Agent { agent_id: id.into(), step: step.into(), engine: engine.map(Into::into), agent: None, title: title.map(Into::into), text: Some(text.into()), ok };
    entry(seq, turn, Role::System, block)
}

/// Le journal de la fixture, tour 5 en cours (un tour fini serait replié par le fil). Appel `d4` :
/// deux enfants finis (Codex, Grok). Appel `d5` : deux enfants homonymes « Recherche » (Codex
/// fini, Claude en cours). Puis le parent poursuit et lance un enfant seul « Audit distant » (`d6`).
pub fn journal() -> Vec<Entry> {
    vec![
        entry(1, 5, Role::User, Block::text("Vérifie le style puis compare deux pistes.")),
        delegate(2, 5, "d4"),
        child(3, 5, "d4-1", "started", Some("codex"), Some("Lint"), "Lance le lint.", None),
        child(4, 5, "d4-2", "started", Some("grok"), Some("Lint"), "Lance le lint.", None),
        child(5, 5, "d4-1", "finished", None, None, "Aucun écart.", Some(true)),
        child(6, 5, "d4-2", "finished", None, None, "cell_limit", Some(false)),
        entry(7, 5, Role::Assistant, Block::text("Le lint est vu ; je compare deux pistes.")),
        delegate(8, 5, "d5"),
        child(9, 5, "d5-1", "started", Some("codex"), Some("Recherche"), "Piste A.", None),
        child(10, 5, "d5-2", "started", Some("claude"), Some("Recherche"), "Piste B.", None),
        child(11, 5, "d5-1", "finished", None, None, "Piste A retenue.", Some(true)),
        entry(12, 5, Role::Assistant, Block::text("Je poursuis pendant ce temps.")),
        delegate(13, 5, "d6"),
        child(14, 5, "d6-1", "started", Some("claude"), Some("Audit distant"), "Audite le module.", None),
        child(15, 5, "d6-1", "message", None, None, "Je lis le module.", None),
    ]
}

/// Les faits de test, par identité exacte : ce que fournirait une source fiable.
pub fn facts() -> FactsTable {
    let mut table = FactsTable::default();
    let d5 = CohortKey { task_id: ID.into(), turn: Some(5), call_id: "d5".into() };
    let d6 = CohortKey { task_id: ID.into(), turn: Some(5), call_id: "d6".into() };
    let studio = || ChildDestination::host("host-b", "Studio");
    table.record(&d5.child("d5-1"), ChildFacts::checked(FactOrigin::HostLog, Some("Astra 6.3"), Some(ChildDestination::SessionHost)).unwrap());
    table.record(&d5.child("d5-2"), ChildFacts::checked(FactOrigin::HostLog, Some("Opus 5.5"), None).unwrap());
    table.record(&d6.child("d6-1"), ChildFacts::checked(FactOrigin::Attachment, Some("Opus 5.5"), studio()).unwrap());
    table
}

/// Un harness de test local : il note chaque appel, sert le journal de la fixture et confirme
/// l'arrêt ciblé (`interrupted`). Aucun fournisseur, aucun réseau.
#[derive(Clone, Default)]
pub struct Double {
    pub calls: Arc<Mutex<Vec<(String, Value)>>>,
}

impl Double {
    pub fn calls_to(&self, method: &str) -> Vec<Value> {
        self.calls.lock().unwrap().iter().filter(|(m, _)| m == method).map(|(_, p)| p.clone()).collect()
    }
}

impl HarnessTransport for Double {
    fn call(&self, method: &str, params: Value) -> HarnessFuture<Value> {
        let ours = params["taskId"] == ID;
        self.calls.lock().unwrap().push((method.to_string(), params));
        let reply = match method {
            "harness_interrupt_agent" => Ok(json!({"status":"interrupted","reason":null})),
            "harness_transcript" if ours => Ok(serde_json::to_value(journal()).unwrap()),
            "harness_transcript" => Ok(json!([])),
            _ => Err(format!("méthode inattendue : {method}")),
        };
        futures::future::ready(reply).boxed()
    }
    fn subscribe(&self, _sink: EventSink) -> HarnessFuture<HarnessSubscription> {
        futures::future::ready(Err("aucun abonnement".into())).boxed()
    }
}

/// Ouvre le fil de la fixture dans une fenêtre de test. `with_facts` : pose la table de faits ;
/// `client` : le harness (par défaut le simulé instantané).
pub fn open_fixture(cx: &mut gpui_kit::TestAppContext, with_facts: bool) -> (gpui_kit::AnyWindowHandle, Entity<AgentsStore>) {
    open_fixture_with(cx, with_facts, None)
}

pub fn open_fixture_with(cx: &mut gpui_kit::TestAppContext, with_facts: bool, client: Option<HarnessClient>) -> (gpui_kit::AnyWindowHandle, Entity<AgentsStore>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(client.unwrap_or_else(|| HarnessClient::new(MockHarness::new(MockOptions::instant())))));
        crate::init(cx);
        if with_facts {
            set_child_facts_source(cx, Arc::new(facts()));
        }
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.tasks.insert(ID.into(), serde_json::from_value(json!({"taskId":ID, "repo":"/projet", "engine":"codex", "state":"running", "isolation":"kernel"})).unwrap());
            s.models.insert("codex".into(), vec![]);
            s.logs.insert(ID.into(), TaskLog { loaded: true, entries: journal(), ..Default::default() });
            s
        });
        AgentsStore::set_global(cx, store.clone());
        let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(760.0), px(1400.0)) })), ..Default::default() };
        let window = gpui_kit::open_window(options, cx, |w, cx| {
            let view = cx.new(|cx| crate::thread::ThreadView::new(ID, w, cx));
            cx.new(|cx| gpui_kit::base::Root::new(view, w, cx))
        })
        .unwrap()
        .0;
        (window, store)
    })
}

fn label(w: &mut gpui_kit::Window, id: &str) -> String {
    w.find(SharedString::from(id.to_string())).label().map(str::to_string).unwrap_or_else(|| panic!("{id} sans nom"))
}

/// Référence 2 : un groupe repliable pour deux moteurs dans un même appel et un même tour, ses
/// décomptes et sa durée ; référence 1 : la ligne compacte d'un enfant sur un autre hôte pendant
/// que le parent poursuit. Chaque ligne ouvre la fiche de son seul enfant (id et tour).
#[gpui_kit::test]
fn fil_groupe_de_moteurs_differents_et_ligne_distante(cx: &mut gpui_kit::TestAppContext) {
    let (window, _store) = open_fixture(cx, true);
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let tabs = ReviewTabs::global(cx);
        let active = |cx: &App| active_tab(&tabs.read(cx).tabs(ID)).clone();
        // Groupe fini de l'appel d4 : décomptes et durée figée (3 s → 6 s).
        assert_eq!(label(w, "agents-2:0"), "2 subagents · 1 done · 1 failed");
        assert_eq!(label(w, "agents-2:0-duration"), "Duration 3s");
        // Groupe du tour 5 : un en cours, un terminé ; replié par défaut.
        assert_eq!(label(w, "agents-8:0"), "2 subagents · 1 in progress · 1 done");
        assert_eq!(w.find("agents-8:0").expanded(), Some(false));
        assert!(label(w, "agents-8:0-duration").starts_with("Duration "));
        assert!(w.try_find("agent-d5-1").is_none(), "replié : aucune ligne d'enfant");
        // Ligne compacte de l'enfant distant : nom, moteur, modèle et hôte de la source fiable.
        assert_eq!(label(w, "agent-d6-1"), "Audit distant · Claude Code · Opus 5.5 · on Studio");
        w.click("agents-8:0", cx);
        w.render_frame(cx);
        assert_eq!(w.find("agents-8:0").expanded(), Some(true));
        // Homonymes distingués par leur id, états indépendants.
        assert_eq!(label(w, "agent-d5-1"), "Recherche · d5-1 · Codex · Astra 6.3 · on the session’s host");
        assert_eq!(label(w, "agent-d5-2"), "Recherche · d5-2 · Claude Code · Opus 5.5");
        // Chaque ligne ouvre la fiche de son seul enfant.
        w.click("agent-d5-2", cx);
        assert_eq!(active(cx), ReviewTab::Agents { agent: Some("d5-2".into()), turn: Some(5) });
        w.click("agent-d5-1", cx);
        assert_eq!(active(cx), ReviewTab::Agents { agent: Some("d5-1".into()), turn: Some(5) });
        w.click("agent-d6-1", cx);
        assert_eq!(active(cx), ReviewTab::Agents { agent: Some("d6-1".into()), turn: Some(5) });
        // En français.
        with_language(Language::French, || w.render_frame(cx));
        assert_eq!(label(w, "agents-8:0"), "2 sous-agents · 1 en cours · 1 terminé");
        assert_eq!(label(w, "agents-2:0"), "2 sous-agents · 1 terminé · 1 en échec");
        assert_eq!(label(w, "agents-2:0-duration"), "Durée 3s");
        assert_eq!(label(w, "agent-d6-1"), "Audit distant · Claude Code · Opus 5.5 · sur Studio");
        assert_eq!(label(w, "agent-d5-1"), "Recherche · d5-1 · Codex · Astra 6.3 · sur l’hôte de la session");
    })
    .unwrap();
}

/// Sans source fiable (la production actuelle) : le moteur du journal seul, ni modèle ni hôte,
/// même quand un titre semble en nommer un.
#[gpui_kit::test]
fn fil_sans_source_fiable_ni_modele_ni_hote(cx: &mut gpui_kit::TestAppContext) {
    let (window, _store) = open_fixture(cx, false);
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(label(w, "agent-d6-1"), "Audit distant · Claude Code");
        w.click("agents-8:0", cx);
        w.render_frame(cx);
        assert_eq!(label(w, "agent-d5-1"), "Recherche · d5-1 · Codex");
        assert_eq!(label(w, "agent-d5-2"), "Recherche · d5-2 · Claude Code");
    })
    .unwrap();
}

/// Une action ciblée n'agit que sur son enfant : arrêter Claude (`d5-2`) dans le groupe à deux
/// moteurs n'arrête ni Codex (`d5-1`, fini), ni l'enfant distant (`d6-1`), ni le parent ; les
/// décomptes suivent. Arrêter ensuite l'enfant fini est refusé sans appel.
#[gpui_kit::test]
fn arret_d_un_seul_enfant_dans_un_groupe_a_deux_moteurs(cx: &mut gpui_kit::TestAppContext) {
    let double = Double::default();
    let (window, store) = open_fixture_with(cx, true, Some(HarnessClient::new(double.clone())));
    store.update(cx, |s, _| {
        s.connected = true;
        s.link = HarnessLink::Ready;
        s.epoch = 1;
        s.rpc_protocol = Some(4);
        s.session_protocols.agent_interrupt_protocol = Some(1);
        s.harness_methods = Some(["harness_interrupt_agent".to_string()].into_iter().collect());
        s.liveness_ms = None;
    });
    cx.run_until_parked();
    let key = |agent: &str| ChildKey { task_id: ID.into(), turn: 5, agent_id: agent.into() };
    assert!(store.update(cx, |s, cx| s.stop_agent(&key("d5-2"), cx)).is_ok());
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(double.calls_to("harness_interrupt_agent"), [json!({"taskId":ID,"expectedTurn":5,"agentId":"d5-2"})]);
        for method in ["harness_interrupt", "harness_stop", "harness_close"] {
            assert!(double.calls_to(method).is_empty(), "{method}");
        }
        assert_eq!(label(w, "agents-8:0"), "2 subagents · 1 done · 1 interrupted");
        w.click("agents-8:0", cx);
        w.render_frame(cx);
        assert_eq!(label(w, "agent-d5-2"), "Recherche · d5-2 · Claude Code · Opus 5.5 · Interrupted");
        assert_eq!(label(w, "agent-d5-1"), "Recherche · d5-1 · Codex · Astra 6.3 · on the session’s host");
        assert_eq!(label(w, "agent-d6-1"), "Audit distant · Claude Code · Opus 5.5 · on Studio");
        assert_eq!(label(w, "agents-2:0"), "2 subagents · 1 done · 1 failed", "l'autre groupe ne bouge pas");
    })
    .unwrap();
    // L'enfant fini du même groupe : refus local, aucun nouvel appel.
    assert!(store.update(cx, |s, cx| s.stop_agent(&key("d5-1"), cx)).is_err());
    cx.run_until_parked();
    assert_eq!(double.calls_to("harness_interrupt_agent").len(), 1);
    store.read_with(cx, |s, _| assert_eq!(s.tasks[ID].state, inser_agents::harness::TaskState::Running, "le parent continue"));
}

/// L'onglet Agents : chaque enfant dit son tour, et son modèle et son hôte seulement s'ils viennent
/// d'une source fiable ; la fiche les répète sous le moteur.
#[gpui_kit::test]
fn onglet_par_destination(cx: &mut gpui_kit::TestAppContext) {
    let (window, _store) = open_fixture(cx, true);
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        let tab = cx.new(|cx| AgentsTab::new(ID, None, w, cx));
        w.replace_root(cx, |w, cx| gpui_kit::base::Root::new(tab.clone(), w, cx));
        w.render_frame(cx);
        assert_eq!(label(w, "agent-d6-1"), "Audit distant · Opus 5.5 · on Studio");
        assert_eq!(label(w, "agent-d5-2"), "Recherche · turn 5 · d5-2 · Opus 5.5");
        assert_eq!(label(w, "agent-d4-2"), "Lint · turn 5 · d4-2", "aucun fait : rien de plus");
        tab.update(cx, |tab, cx| tab.set_agent_at(Some("d6-1".into()), Some(5), cx));
        w.render_frame(cx);
        assert_eq!(label(w, "agent-sheet-facts"), "Model Opus 5.5 · on Studio");
        with_language(Language::French, || w.render_frame(cx));
        assert_eq!(label(w, "agent-sheet-facts"), "Modèle Opus 5.5 · sur Studio");
        tab.update(cx, |tab, cx| tab.set_agent_at(Some("d4-2".into()), Some(5), cx));
        w.render_frame(cx);
        assert!(w.try_find("agent-sheet-facts").is_none(), "sans fait, aucune ligne");
    })
    .unwrap();
}
