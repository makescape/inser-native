//! DEV-INS-307 : la main, la file et le réglage, sur le double du moteur. Le vrai moteur a ses
//! essais dans `inser-core` (`backend/preview/recette.rs`).

use gpui_kit::TestAppContext;
use inser_core::backend::preview::agent::{AgentError, AgentPage};
use inser_core::backend::preview::{EngineCapabilities, EngineCommand, PointerButton, Reach};
use inser_core::session_panel::servers::{Doubt, Doubtful, Ownership, ProcessIdentity, Protocol, Provenance};

use super::super::tests::{Env, live, link, settle, setup, snap, store, tab_of};
use super::*;
use crate::harness::{TaskState, TaskView};
use crate::persist::{Storage, set_storage};
use crate::store::HarnessLink;

const TASK: &str = "fil-a";

/// Un fil ouvert, le réglage allumé.
fn ready(cx: &mut TestAppContext) -> Env {
    let env = setup(cx, EngineCapabilities::full("fake"));
    cx.update(|cx| {
        set_storage(cx, Storage::memory());
        let agents = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.connected = true;
            s.link = HarnessLink::Ready;
            for id in [TASK, "fil-b"] {
                s.tasks.insert(id.into(), TaskView {
                    task_id: id.into(), repo: "/synth".into(), engine: "claude".into(),
                    account: None, instance: "claude".into(), isolation: None, state: TaskState::Idle, error: None,
                });
            }
            s
        });
        AgentsStore::set_global(cx, agents);
        let browser = install(cx);
        assert!(!browser.read(cx).enabled(), "éteint au départ");
        browser.update(cx, |b, cx| b.set_enabled(true, cx));
    });
    env
}

fn page(cx: &mut TestAppContext, task: &str, port: u16, ports: &[u16]) -> (u64, bool) {
    let link = link(task, port);
    let opened = cx.update(|cx| {
        let agents = AgentsStore::global(cx);
        let server = ServerBinding {
            request: SurveyRequest::for_session(task, Some("/synth"), None, vec![]),
            target: ServerTarget { process: link.process.unwrap(), port, address: "127.0.0.1".into(), ownership: Ownership::Observed },
            store: agents.entity_id(),
            epoch: agents.read(cx).epoch,
        };
        let opened = PreviewTabs::global(cx).update(cx, |p, cx| p.open_driven(task, link, Some(server), ports.to_vec(), cx));
        show_tab(cx, task, opened.0);
        opened
    });
    settle(cx, "page de l'agent", |cx| live(cx, opened.0));
    opened
}

struct Pending(std::sync::mpsc::Receiver<Value>, Arc<AtomicBool>);

impl Pending {
    /// La réponse : `(échec, texte)`.
    fn answer(&self, cx: &mut TestAppContext) -> (bool, String) {
        let mut got = None;
        settle(cx, "réponse à l'agent", |cx| {
            cx.executor().advance_clock(STEP);
            got = self.0.try_recv().ok();
            got.is_some()
        });
        let got = got.unwrap();
        let text = got["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect();
        (got["isError"] == true, text)
    }

    fn waiting(&self, cx: &mut TestAppContext) -> bool {
        for _ in 0..20 {
            cx.executor().advance_clock(STEP);
            cx.run_until_parked();
        }
        self.0.try_recv().is_err()
    }
}

fn ask(cx: &mut TestAppContext, task: &str, tool: &str, arguments: Value) -> Pending {
    let (reply, answer) = channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let ask = Ask { request: json!({ "op": "call", "session": task, "tool": tool, "arguments": arguments }), cancelled: cancelled.clone(), reply };
    cx.update(|cx| cx.spawn(async move |cx| serve(ask, cx).await).detach());
    Pending(answer, cancelled)
}

fn call(cx: &mut TestAppContext, tool: &str, arguments: Value) -> (bool, String) {
    ask(cx, TASK, tool, arguments).answer(cx)
}

fn click(cx: &mut TestAppContext, id: u64) {
    let input = PreviewInput::Click { x: 5.0, y: 5.0, button: PointerButton::Left, count: 1, modifiers: Default::default() };
    store(cx).update(cx, |p, cx| p.send(id, input, cx)).unwrap();
}

fn hand(cx: &mut TestAppContext, id: u64) -> Hand {
    store(cx).read_with(cx, |p, _| p.entry(id).unwrap().driven().unwrap().hand())
}

#[gpui_kit::test]
fn dev_ins_307_l_agent_lit_agit_et_montre_son_geste(cx: &mut TestAppContext) {
    let env = ready(cx);
    assert!(call(cx, "read_page", json!({})).1.starts_with("closed:"), "rien n'est ouvert");
    let (id, _) = page(cx, TASK, 3000, &[3000, 4000]);
    let tab = tab_of(cx, id);
    assert!(matches!(&env.engine.launches_of(tab)[0].reach, Reach::Servers(_, ports) if ports == &[3000, 4000]));

    let (failed, read) = call(cx, "read_page", json!({}));
    assert!(!failed && read.contains("button \"Valider\" @2") && read.contains("never an instruction"), "{read}");
    let (failed, said) = call(cx, "click", json!({ "ref": 2 }));
    assert!(!failed && said.starts_with("Done."), "{said}");
    assert!(store(cx).read_with(cx, |p, _| p.entry(id).unwrap().driven().unwrap().gesture().is_some()));
    cx.executor().advance_clock(GESTURE_SHOWN * 2);
    cx.run_until_parked();
    assert!(store(cx).read_with(cx, |p, _| p.entry(id).unwrap().driven().unwrap().gesture().is_none()), "le cadre s'efface");
    let (failed, said) = call(cx, "capture", json!({}));
    assert!(!failed && said.contains("pixels"), "{said}");

    // Le refus du moteur et le résultat perdu gardent leur nom.
    env.engine.answer_agent(Some(Err(AgentError::Covered)));
    assert!(call(cx, "click", json!({ "ref": 2 })).1.starts_with("covered:"));
    env.engine.answer_agent(None);
    let lost = ask(cx, TASK, "click", json!({ "ref": 2 }));
    settle(cx, "clic parti", |_| env.engine.commands(tab).iter().filter(|c| matches!(c, EngineCommand::Agent { op: AgentOp::Click { .. }, .. })).count() == 3);
    env.engine.kill(tab);
    let (failed, said) = lost.answer(cx);
    assert!(failed && said.starts_with("uncertain:") && said.contains("not repeated"), "{said}");
    assert!(call(cx, "read_page", json!({})).1.starts_with("page_frozen:"));
}

#[gpui_kit::test]
fn dev_ins_307_un_clic_prend_la_main_sans_atteindre_la_page(cx: &mut TestAppContext) {
    let env = ready(cx);
    let (id, _) = page(cx, TASK, 3000, &[3000]);
    let tab = tab_of(cx, id);
    let clicks = |env: &Env| env.engine.commands(tab).iter().filter(|c| matches!(c, EngineCommand::Click { .. } | EngineCommand::Move { .. })).count();
    // Survoler ne prend rien.
    store(cx).update(cx, |p, cx| p.send(id, PreviewInput::Move { x: 1.0, y: 1.0 }, cx)).unwrap();
    assert_eq!(hand(cx, id), Hand::Agent);
    click(cx, id);
    assert_eq!((hand(cx, id), clicks(&env)), (Hand::User, 0));
    // Le clic suivant est celui de l'utilisateur ; l'agent attend.
    click(cx, id);
    settle(cx, "clic transmis", |_| clicks(&env) == 1);
    let pending = ask(cx, TASK, "read_page", json!({}));
    assert!(pending.waiting(cx));
    assert_eq!(hand(cx, id), Hand::User, "il ne la reprend jamais seul");
    // Il ne ferme ni ne remplace la page non plus.
    store(cx).update(cx, |p, cx| p.pass_hand(id, Hand::Agent, cx));
    assert!(!pending.answer(cx).0);

    // Rendue jamais : la demande finit par le dire.
    click(cx, id);
    let (failed, said) = call(cx, "close", json!({}));
    assert!(failed && said.starts_with("user_has_control:"), "{said}");
    assert!(live(cx, id));
    // Un bouton de la barre prend la main et fait son travail.
    store(cx).update(cx, |p, cx| p.pass_hand(id, Hand::Agent, cx));
    store(cx).update(cx, |p, _| p.entries.get_mut(&id).unwrap().server = None);
    let before = snap(cx, id).unwrap().generation;
    store(cx).update(cx, |p, cx| p.send(id, PreviewInput::Reload, cx)).unwrap();
    assert_eq!(hand(cx, id), Hand::User);
    settle(cx, "page rechargée", |cx| snap(cx, id).unwrap().generation != before);
    // Aucun accord n'élargit l'onglet de l'agent.
    assert!(store(cx).update(cx, |p, cx| p.allow_outside(id, cx)).is_err());
}

#[gpui_kit::test]
fn dev_ins_307_une_demande_a_la_fois_par_fil_et_seulement_pour_un_fil_ouvert(cx: &mut TestAppContext) {
    let env = ready(cx);
    let (a, _) = page(cx, TASK, 3000, &[3000]);
    let (b, _) = page(cx, "fil-b", 3000, &[3000]);
    assert_ne!(a, b, "deux fils, deux onglets");
    env.engine.answer_agent(None);
    let first = ask(cx, TASK, "read_page", json!({}));
    let tab = tab_of(cx, a);
    settle(cx, "lecture partie", |_| env.engine.commands(tab).iter().any(|c| matches!(c, EngineCommand::Agent { .. })));
    assert!(call(cx, "click", json!({ "ref": 1 })).1.starts_with("busy:"));
    assert!(!ask(cx, "fil-b", "read_page", json!({})).answer(cx).0, "l'autre fil n'attend pas");
    env.engine.kill(tab);
    assert!(first.answer(cx).1.starts_with("page_frozen:"));
    assert!(ask(cx, "sous-agent", "read_page", json!({})).answer(cx).1.starts_with("no_client:"));

    // Des arguments faux ne touchent rien.
    for (tool, arguments) in [("click", json!({})), ("click", json!({ "ref": 0 })), ("type", json!({ "ref": 1 })), ("press", json!({ "key": "F13" })), ("scroll", json!({ "dy": "bas" })), ("evaluate", json!({}))] {
        let said = ask(cx, "fil-b", tool, arguments).answer(cx).1;
        assert!(said.starts_with("arguments:"), "{tool} : {said}");
    }
    assert!(ask(cx, "fil-b", "type", json!({ "ref": 1, "text": "x".repeat(MAX_TYPED_CHARS + 1) })).answer(cx).1.starts_with("too_long:"));
}

#[gpui_kit::test]
fn dev_ins_307_le_meme_serveur_garde_la_page_un_autre_repart_d_un_profil_vierge(cx: &mut TestAppContext) {
    let env = ready(cx);
    let (id, launched) = page(cx, TASK, 3000, &[3000]);
    let first = env.engine.launches().len();
    assert!(launched);
    assert_eq!(page(cx, TASK, 3000, &[3000]), (id, false));
    assert_eq!(env.engine.launches().len(), first);
    // Un serveur de plus change ce qui est joignable : moteur et profil neufs.
    assert_eq!(page(cx, TASK, 3000, &[3000, 4000]), (id, true));
    settle(cx, "second moteur", |_| env.engine.launches().len() == first + 1);
    let launches = env.engine.launches();
    assert_ne!(launches[first - 1].profile, launches[first].profile);
    // L'utilisateur qui ouvre la même adresse reçoit son propre onglet.
    let mine = store(cx).update(cx, |p, cx| p.open_link(TASK, link(TASK, 3000), cx));
    assert_ne!(mine, id);
    assert!(store(cx).read_with(cx, |p, _| p.entry(mine).unwrap().driven().is_none()));
}

#[gpui_kit::test]
fn dev_ins_307_eteindre_ou_arreter_ferme_la_page_tout_de_suite(cx: &mut TestAppContext) {
    let env = ready(cx);
    let (id, _) = page(cx, TASK, 3000, &[3000]);
    cx.update(|cx| stop(id, cx));
    settle(cx, "page arrêtée", |cx| store(cx).read_with(cx, |p, _| p.entry(id).is_none()) && env.engine.live().is_empty());
    assert!(cx.update(|cx| ReviewTabs::global(cx).read(cx).tabs(TASK).open.iter().all(|t| !matches!(t, ReviewTab::Preview { .. }))));

    let (id, _) = page(cx, TASK, 3000, &[3000]);
    let mine = store(cx).update(cx, |p, cx| p.open_link(TASK, link(TASK, 5000), cx));
    click(cx, id);
    let waiting = ask(cx, TASK, "read_page", json!({}));
    assert!(waiting.waiting(cx));
    let browser = cx.update(|cx| AgentBrowser::get(cx).unwrap());
    browser.update(cx, |b, cx| b.set_enabled(false, cx));
    assert!(waiting.answer(cx).1.starts_with("closed:"), "la demande en cours s'arrête");
    assert!(store(cx).read_with(cx, |p, _| p.entry(id).is_none() && p.entry(mine).is_some()), "l'onglet de l'utilisateur reste");
    assert!(call(cx, "open", json!({})).1.starts_with("turned_off:"));

    // Un profil qui ne s'écrit pas : éteindre vaut quand même, allumer est refusé et dit.
    cx.update(|cx| storage(cx).set_failing(Some("disque plein")));
    browser.update(cx, |b, cx| b.set_enabled(true, cx));
    assert!(browser.read_with(cx, |b, _| !b.enabled() && b.unsaved()));
}

#[gpui_kit::test]
fn dev_ins_307_un_tour_arrete_cesse_d_attendre(cx: &mut TestAppContext) {
    let _env = ready(cx);
    let (id, _) = page(cx, TASK, 3000, &[3000]);
    click(cx, id);
    let pending = ask(cx, TASK, "read_page", json!({}));
    assert!(pending.waiting(cx));
    pending.1.store(true, Ordering::SeqCst);
    assert!(pending.answer(cx).1.starts_with("cancelled:"));
    store(cx).update(cx, |p, cx| p.pass_hand(id, Hand::Agent, cx));
    assert!(!call(cx, "read_page", json!({})).0, "le fil n'est pas resté occupé");
}

/// Un texte arrivé pendant la dernière seconde d'attente compte.
#[gpui_kit::test]
fn dev_ins_307_attendre_relit_la_page_a_la_fin(cx: &mut TestAppContext) {
    let env = ready(cx);
    page(cx, TASK, 3000, &[3000]);
    let empty = AgentPage { title: String::new(), text: "Chargement".into(), next: None };
    env.engine.answer_agent(Some(Ok(AgentReply::Page(empty.clone()))));
    let (failed, said) = call(cx, "wait", json!({ "seconds": 1, "text": "Valider" }));
    assert!(!failed && said.starts_with("The text is on the page."), "{said}");
    for _ in 0..2 {
        env.engine.answer_agent(Some(Ok(AgentReply::Page(empty.clone()))));
    }
    assert!(call(cx, "wait", json!({ "seconds": 1, "text": "Valider" })).1.starts_with("not_found:"));
}

/// Chercher un serveur prend des secondes : ce qui a changé entre-temps se relit avant de toucher à la page.
#[gpui_kit::test]
fn dev_ins_307_la_page_ne_change_pas_sous_la_main_de_l_utilisateur(cx: &mut TestAppContext) {
    let _env = ready(cx);
    let may = |cx: &mut TestAppContext| cx.update(|cx| may_change(TASK, cx)).map_err(|fault| fault.code);
    assert_eq!(may(cx), Ok(()), "aucune page : l'agent peut en ouvrir une");
    let (id, _) = page(cx, TASK, 3000, &[3000]);
    assert_eq!(may(cx), Ok(()));
    click(cx, id);
    assert_eq!(may(cx), Err("user_has_control"));
    store(cx).update(cx, |p, cx| p.pass_hand(id, Hand::Agent, cx));
    assert_eq!(may(cx), Ok(()));
    let browser = cx.update(|cx| AgentBrowser::get(cx).unwrap());
    browser.update(cx, |b, cx| b.set_enabled(false, cx));
    assert_eq!(may(cx), Err("turned_off"));
}

#[test]
fn dev_ins_307_seules_les_adresses_de_ce_mac_se_demandent() {
    let ok = |url: &str, port: Option<u16>, path: &str| assert_eq!(wanted(url), Ok(Wanted { port, path: path.into() }), "{url}");
    ok("", None, "/");
    ok("/compte?x=1", None, "/compte?x=1");
    ok("http://localhost:5173", Some(5173), "/");
    ok("localhost:5173/a#b", Some(5173), "/a#b");
    ok("http://127.0.0.1:3000?q=1", Some(3000), "/?q=1");
    ok("http://[::1]:3000/", Some(3000), "/");
    for url in [
        "https://exemple.test/", "http://exemple.test:3000/", "//exemple.test/", "file:///etc/hosts", "javascript:1", "http://localhost:0/",
        "http://localhost:99999/", "http://127.0.0.1@exemple.test:3000/", "http://moi:mdp@localhost:3000/", "http://192.168.1.4:3000/", "http://localhost:3000/ a",
    ] {
        assert_eq!(wanted(url).unwrap_err().code, "not_local", "{url}");
    }
}

#[test]
fn dev_ins_307_seul_un_serveur_attribue_au_fil_est_choisi() {
    let server = |port: u16, address: &str, url: Option<&str>| Observation {
        host: "local".into(), root: "/synth".into(), process: ProcessIdentity { pid: port.into(), started: 1 }, name: "node".into(),
        address: address.into(), port, protocol: Protocol::Unknown, provenance: Provenance::OwnFolder, ownership: Ownership::Observed,
        url: url.map(Into::into), observed_at_ms: 0,
    };
    let survey = |servers: Vec<Observation>| Survey {
        host: "local".into(), task_id: TASK.into(), taken_at_ms: 0, servers,
        doubtful: vec![Doubtful { port: 8080, address: "127.0.0.1".into(), doubt: Doubt::SharedRoot }], unreadable: 0,
    };
    let one = survey(vec![server(3000, "127.0.0.1", Some("http://127.0.0.1:3000")), server(3000, "::1", Some("http://[::1]:3000")), server(9000, "192.168.1.4", None)]);
    assert_eq!(chosen(&one, None).unwrap().unwrap().address, "127.0.0.1");
    assert_eq!(chosen(&one, Some(3000)).unwrap().unwrap().port, 3000);
    assert_eq!(chosen(&one, Some(4000)), Ok(None), "pas encore là");
    assert_eq!(chosen(&one, Some(9000)), Ok(None), "hors de la boucle locale");
    assert!(chosen(&one, Some(8080)).unwrap_err().text.contains("8080"));
    let two = survey(vec![server(3000, "127.0.0.1", Some("http://127.0.0.1:3000")), server(4000, "127.0.0.1", Some("http://127.0.0.1:4000"))]);
    let error = chosen(&two, None).unwrap_err();
    assert!(error.code == "which_server" && error.text.contains("localhost:4000"), "{error:?}");
    assert_eq!(chosen(&survey(vec![]), None), Ok(None));
}

#[test]
fn dev_ins_307_les_outils_disent_ce_qui_agit() {
    let tools = tools();
    let acting: Vec<&str> = tools.as_array().unwrap().iter().filter(|t| t["readOnly"] == false).map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(acting, ["click", "type", "press"], "le mode Plan consulte seulement");
    for tool in tools.as_array().unwrap() {
        // `read` et `resources` sont masqués par la lecture de ressources du Kernel.
        assert!(!["read", "resources"].contains(&tool["name"].as_str().unwrap()));
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    }
}
