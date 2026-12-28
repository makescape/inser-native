use super::*;
use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_agents::compose::drafts::{Draft, DraftsStore};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{Block, Entry, Executor, HarnessClient, Role, mock::{MockHarness, MockOptions}, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::settings::pages::SettingsPage;
use inser_agents::store::{EnginesRead, EntryReveal, TaskLog, View};
use inser_core::i18n::{Language, with_language};
use serde_json::json;

const ID: &str = "desk-fiche";
const LOGIN: &str = "Sign in to Grok with a device code or reconnect the official CLI";

fn transcript() -> Vec<Entry> {
    let entry = |seq, turn, role, block| Entry {
        v: 1, seq, ts_ms: seq + 100, turn: Some(turn), role, message: None, content: vec![block], origin: None,
    };
    let step = |seq, id: &str, engine: &str, result: Option<bool>, text: &str| entry(seq, 1, Role::System, Block::Agent {
        agent_id: id.into(), engine: Some(engine.into()), agent: None, title: Some("Lire app.py".into()),
        step: if result.is_some() { "finished" } else { "started" }.into(), text: Some(text.into()), ok: result,
    });
    vec![
        entry(19, 1, Role::User, Block::text("Vérifie app.py.")),
        entry(21, 1, Role::User, Block::text("Précision pendant le tour.")),
        entry(22, 1, Role::Assistant, Block::ToolUse { id: "c".into(), name: "delegate".into(), input: json!({}), executor: Executor::Harness }),
        step(23, "c-1", "grok", None, "A"),
        step(24, "c-2", "claude", None, "B"),
        step(25, "c-3", "grok", None, "C"),
        step(26, "c-1", "grok", Some(false), LOGIN),
        step(27, "c-2", "claude", Some(true), "OK"),
        step(28, "c-3", "grok", Some(false), "cell_limit"),
        entry(29, 1, Role::Assistant, Block::text("Fini.")),
        entry(34, 2, Role::User, Block::text("Bleu")),
        entry(37, 2, Role::Assistant, Block::text("Bleu")),
    ]
}

// Profil local en mémoire. Aucun départ de tour, de connexion fournisseur ou de délégation.
async fn setup(bash: bool, cx: &mut TestAppContext) -> Entity<AgentsStore> {
    let store = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        let host = MockHarness::new(MockOptions::instant());
        // La version de démonstration et son chemin Windows ne prouvent pas la famille du profil.
        host.set_override("harness_status", Some(std::sync::Arc::new(move |params, host| {
            let status = host.real_call("harness_status", params);
            Box::pin(async move {
                let mut status = status.await?;
                status["version"] = json!(if bash { "orcharness-bash dev" } else { "orcharness-kernel dev" });
                status["rpcProtocol"] = json!(4);
                status["dataDir"] = json!("/profil-fiche-test");
                Ok(status)
            })
        })));
        set_harness_client(cx, Some(HarnessClient::new(host)));
        crate::init(cx);
        let store = cx.new(|_| AgentsStore::empty());
        AgentsStore::set_global(cx, store.clone());
        store
    });
    let connected = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    connected.await;
    store.update(cx, |s, cx| {
        assert_eq!(s.is_bash(), bash);
        s.engines_read = EnginesRead::Loaded;
        s.engines = vec![serde_json::from_value(json!({
            "id":"grok", "name":"Grok", "logo":"grok", "provider":"grok", "providerName":"Grok",
            "accounts":true, "isolation":"kernel", "loginMethods":["device"]
        })).unwrap()];
        s.tasks.insert(ID.into(), serde_json::from_value(json!({
            "taskId":ID, "repo":"/exemple", "engine":"codex", "state":"idle", "isolation":"kernel"
        })).unwrap());
        s.logs.insert(ID.into(), TaskLog { loaded: true, entries: transcript(), ..Default::default() });
        s.open_session(ID, false, cx);
        assert!(s.session_connected(ID) && s.draft_profile().contains('-'));
    });
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(ID, Draft::text("MIRABELLE"), cx)));
    store
}

fn sheet(id: &'static str, cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<AgentsTab>) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(300.), px(520.)) })),
        ..Default::default()
    };
    cx.update(|cx| gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| AgentsTab::new(ID, Some(id.into()), w, cx).with_turn(Some(1)))).unwrap())
}

#[gpui_kit::test]
async fn dev_ins_251_parent_du_bon_tour_sur_bash_sans_prendre_le_guidage(cx: &mut TestAppContext) {
    let store = setup(true, cx).await;
    let thread = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| crate::thread::Timeline::new(ID, w, cx))).unwrap().0);
    cx.update_window(thread, |_, w, cx| w.render_frame(cx)).unwrap();
    let (window, _) = sheet("c-2", cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("agent-sheet-show-turn").label(), Some("Show turn 1"));
        with_language(Language::French, || w.render_frame(cx));
        assert_eq!(w.find("agent-sheet-show-turn").label(), Some("Voir le tour 1"));
        assert!(w.try_find("agent-sheet-settings").is_none());
        w.click("agent-sheet-show-turn", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(thread, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("thread-revealed-19:0").is_some());
        assert!(w.try_find("thread-revealed-21:0").is_none());
        assert_eq!(w.find("thread-reveal-status").label(), Some("Turn 1 shown"));
        assert_eq!(DraftsStore::global(cx).read(cx).draft(ID).text, "MIRABELLE");
        assert_eq!(store.read(cx).logs[ID].entries, transcript());
    }).unwrap();
}

#[gpui_kit::test]
async fn dev_ins_252_reglages_sur_le_seul_incident_de_connexion_prouve(cx: &mut TestAppContext) {
    let store = setup(false, cx).await;
    let (window, tab) = sheet("c-3", cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("agent-sheet-settings").is_none(), "incident générique");
        tab.update(cx, |t, cx| t.set_agent_at(Some("c-1".into()), Some(1), cx));
        w.render_frame(cx);
        assert_eq!(w.find("agent-sheet-settings").label(), Some("Grok settings"));
        with_language(Language::French, || w.render_frame(cx));
        assert_eq!(w.find("agent-sheet-settings").label(), Some("Réglages de Grok"));
        for _ in 0..5 {
            w.press("tab", cx);
            if w.find("agent-sheet-settings").focused() == Some(true) { break }
        }
        assert_eq!(w.find("agent-sheet-settings").focused(), Some(true));
        w.press("enter", cx);
        assert_eq!(store.read(cx).view, View::Settings);
        assert_eq!(store.read(cx).settings_page, SettingsPage::engine("grok"));
        assert_eq!(DraftsStore::global(cx).read(cx).draft(ID).text, "MIRABELLE");
        assert_eq!(store.read(cx).logs[ID].entries, transcript());
    }).unwrap();
}

#[gpui_kit::test]
async fn dev_ins_251_un_tour_remplace_ne_devient_jamais_la_cible(cx: &mut TestAppContext) {
    let store = setup(false, cx).await;
    let key = ChildKey { task_id: ID.into(), agent_id: "c-2".into(), turn: 1 };
    store.update(cx, |s, cx| {
        let seen = s.child_links(&key).unwrap();
        assert_eq!(seen.parent_turn(), Some(1));
        s.show_child_turn(&seen, cx);
        // Réécriture entre le clic et le montage, à longueur et numéro inchangés.
        s.logs.get_mut(ID).unwrap().entries[0].content = vec![Block::text("Autre texte")];
        assert_eq!(s.take_reveal(ID), Some(EntryReveal::Parent { turn: 1, seq: None }));
        assert_eq!(s.take_reveal(ID), None);
        s.show_child_turn(&seen, cx);
        assert_eq!(s.take_reveal(ID), None, "ancien bouton sans effet");
        let current = s.child_links(&key).unwrap();
        s.show_child_turn(&current, cx);
        assert_eq!(s.take_reveal(ID), Some(EntryReveal::Parent { turn: 1, seq: Some(19) }));
        s.show_child_turn(&current, cx);
        s.reveal_entry(ID, 34, cx);
        assert_eq!(s.take_reveal(ID), Some(EntryReveal::Found(34)), "la dernière navigation gagne");
        let entries = &mut s.logs.get_mut(ID).unwrap().entries;
        entries[0].role = Role::System;
        assert!(s.child_links(&key).is_none(), "pas de repli sur le guidage");
        s.logs.get_mut(ID).unwrap().entries = transcript();
        s.logs.get_mut(ID).unwrap().entries.push(transcript()[4].clone());
        assert!(s.child_links(&key).is_none(), "deux départs identiques");
        s.logs.get_mut(ID).unwrap().entries = transcript();
        s.logs.get_mut(ID).unwrap().entries[0].turn = Some(3);
        s.logs.get_mut(ID).unwrap().entries[1].turn = Some(3);
        assert!(s.child_links(&key).is_none(), "même position, autre tour physique");
    });
}

#[gpui_kit::test]
async fn dev_ins_252_un_ancien_bouton_ne_suit_pas_un_changement_d_hote_ou_de_moteur(cx: &mut TestAppContext) {
    let store = setup(false, cx).await;
    let key = ChildKey { task_id: ID.into(), agent_id: "c-1".into(), turn: 1 };
    store.update(cx, |s, cx| {
        let seen = s.child_links(&key).unwrap();
        assert_eq!(seen.settings_engine(), Some("grok"));
        let settings = |s: &AgentsStore| s.child_links(&key).and_then(|l| l.settings_engine());
        s.bash = true;
        assert_eq!(settings(s), None);
        s.show_child_settings(&seen, cx);
        assert_eq!(s.view, View::Sessions);
        s.bash = false;
        for (index, replacement) in [(3, None), (6, None), (3, Some("claude")), (6, Some("codex"))] {
            let entries = &mut s.logs.get_mut(ID).unwrap().entries;
            *entries = transcript();
            let Block::Agent { engine, .. } = &mut entries[index].content[0] else { panic!() };
            *engine = replacement.map(Into::into);
            assert_eq!(settings(s), None);
        }
        s.logs.get_mut(ID).unwrap().entries = transcript();
        let Block::Agent { ok, .. } = &mut s.logs.get_mut(ID).unwrap().entries[6].content[0] else { panic!() };
        *ok = Some(true);
        assert_eq!(settings(s), None, "un texte de modèle ne suffit pas");
        s.logs.get_mut(ID).unwrap().entries = transcript();
        s.engines_read = EnginesRead::Pending;
        assert_eq!(settings(s), None);
        s.engines_read = EnginesRead::Loaded;
        s.epoch += 1;
        s.show_child_settings(&seen, cx);
        assert_eq!(s.view, View::Sessions, "reconnexion");
        let current = s.child_links(&key).unwrap();
        s.engines.clear();
        assert_eq!(settings(s), None);
        s.show_child_settings(&current, cx);
        assert_eq!(s.view, View::Sessions, "moteur disparu");
    });
}
