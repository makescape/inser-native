use std::sync::Arc;

use gpui_kit::{AnyWindowHandle, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::HarnessLink;
use inser_core::i18n::{Language, with_language};
use serde_json::{Value, json};

use super::*;

const ID: &str = "desk-1-abcdef";

fn lane(name: &str, seq: i64, drifted: bool) -> Value {
    json!({
        "root": {"rootId": format!("x-{name}"), "path": format!("/w/{name}"), "primary": false, "state": "present"},
        "files": [{"path": "src/index.rs", "status": "M", "add": 1, "del": 1, "binary": false, "lines": [
            {"a": 1, "b": null, "kind": "-", "text": "avant"}, {"a": null, "b": 1, "kind": "+", "text": "après"}
        ]}],
        "drifted": if drifted { json!(["src/index.rs"]) } else { json!([]) },
        "truncated": false, "seq": seq, "restoring": false
    })
}

fn slot(lanes: Value) -> ChangesSlot {
    let data = serde_json::from_value(json!({
        "state": "ready", "repo": "/w/api", "base": "b", "checkpoint": null, "files": [], "truncated": false, "roots": lanes
    })).unwrap();
    ChangesSlot::Ready { data }
}

fn open(cx: &mut TestAppContext, lanes: Value) -> (AnyWindowHandle, Entity<AgentsStore>, MockHarness) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        inser_agents_ui::init(cx);
        let mock = MockHarness::new(MockOptions::default());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.harness_methods = Some(["harness_changes", "harness_root_restore"].iter().map(|m| m.to_string()).collect());
            s.tasks.insert(ID.into(), serde_json::from_value(json!({"taskId": ID, "repo": "/w/api", "engine": "codex", "state": "idle"})).unwrap());
            s.changes.insert(ID.into(), slot(lanes));
            s
        });
        AgentsStore::set_global(cx, store.clone());
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(420.), px(640.)) })),
            ..Default::default()
        };
        let window = gpui_kit::open_window(options, cx, |_, cx| cx.new(|cx| FolderLanes::new(ID.into(), store.clone(), cx))).unwrap();
        (window.0, store, mock)
    })
}

fn label(w: &mut Window, id: (&'static str, usize)) -> String {
    w.find(id).label().unwrap_or_default().to_string()
}

/// Deux dépôts au même chemin : chacun a sa ligne, son diff et sa seule annulation.
#[gpui_kit::test]
fn dev_ins_96_annuler_un_dossier_ne_demande_rien_pour_l_autre(cx: &mut TestAppContext) {
    let (window, store, mock) = open(cx, json!([lane("client", 12, false), lane("docs", 20, false)]));
    // La première réponse se perd ; la demande suivante garde sa clé.
    mock.set_override("harness_root_restore", Some(Arc::new(|_, _| Box::pin(async { Err("connexion perdue".to_owned()) }))));
    cx.update_window(window, |_, w, cx| with_language(Language::French, || {
        w.refresh();
        w.render_frame(cx);
        assert!(label(w, ("folder-lane-name", 0)).contains("client, /w/client, 1 fichier"));
        assert!(label(w, ("folder-lane-name", 1)).contains("docs, /w/docs, 1 fichier"));
        assert_eq!(label(w, ("folder-file", 1)), "src/index.rs, docs, Modifié, +1 −1");
        w.click(("folder-file", 1usize), cx);
        w.render_frame(cx);
        w.click(("folder-undo", 0usize), cx);
        w.render_frame(cx);
        assert!(label(w, ("folder-undo-question", 0)).contains("1 fichier dans client"));
        assert!(w.try_find(("folder-undo", 0usize)).is_none(), "une seule action de ce nom pendant la question");
        assert_eq!(label(w, ("folder-undo-cancel", 0)), "Garder les changements");
        // Échap rend le bouton, sans demande.
        w.press("escape", cx);
        w.render_frame(cx);
        assert!(w.try_find(("folder-undo-question", 0usize)).is_none());
        w.click(("folder-undo", 0usize), cx);
        w.render_frame(cx);
        w.click(("folder-undo-confirm", 0usize), cx);
    })).unwrap();
    cx.run_until_parked();
    let first = mock.calls_to("harness_root_restore");
    assert_eq!(first.len(), 1);
    assert_eq!((&first[0]["rootId"], &first[0]["expectedSeq"]), (&json!("x-client"), &json!(12)));
    store.update(cx, |s, _| {
        assert!(matches!(s.folder_notice(ID, "x-client"), Some(FolderNotice::Refused(text)) if text.contains("unconfirmed")));
        assert!(s.folder_notice(ID, "x-docs").is_none());
        s.changes.insert(ID.into(), slot(json!([lane("client", 12, false), lane("docs", 20, false)])));
    });
    let restored = json!({"status": "restored", "rootId": "x-client", "files": ["src/index.rs"], "seq": 30});
    mock.set_override("harness_root_restore", Some(Arc::new(move |_, _| {
        let restored = restored.clone();
        Box::pin(async move { Ok(restored) })
    })));
    store.update(cx, |s, cx| {
        let lane = s.root_changes(ID).unwrap()[0].clone();
        s.restore_folder(ID, &lane, cx).detach();
        // Un second geste pendant la demande n'en ajoute pas.
        s.restore_folder(ID, &lane, cx).detach();
    });
    cx.run_until_parked();
    let calls = mock.calls_to("harness_root_restore");
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["idempotencyKey"], calls[1]["idempotencyKey"]);
    store.update(cx, |s, _| assert!(matches!(s.folder_notice(ID, "x-client"), Some(FolderNotice::Done(_)))));
}

/// Un fichier changé depuis, un tour en cours ou un dossier perdu : le bouton est grisé et dit pourquoi.
#[gpui_kit::test]
fn dev_ins_96_un_dossier_change_ou_absent_ne_s_annule_pas(cx: &mut TestAppContext) {
    let mut gone = lane("docs", 20, false);
    gone["root"]["state"] = json!("replaced");
    let (window, store, mock) = open(cx, json!([lane("client", 12, true), gone]));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(label(w, ("folder-file", 0)).contains("changed since"));
        assert!(label(w, ("folder-lane-name", 1)).contains("Another folder is at this path"));
        for at in [0usize, 1] {
            w.click(("folder-undo", at), cx);
            w.render_frame(cx);
            assert!(w.try_find(("folder-undo-question", at)).is_none());
        }
    }).unwrap();
    store.update(cx, |s, cx| {
        for lane in s.root_changes(ID).unwrap().to_vec() {
            s.restore_folder(ID, &lane, cx).detach();
        }
        s.changes.insert(ID.into(), slot(json!([lane("client", 12, false)])));
        s.tasks.get_mut(ID).unwrap().state = TaskState::Running;
        let lane = s.root_changes(ID).unwrap()[0].clone();
        assert_eq!(s.restore_folder_refusal(ID, &lane), Some("Wait for the end of the turn."));
        // Une lecture dépassée n'est plus ce que l'utilisateur a sous les yeux.
        s.tasks.get_mut(ID).unwrap().state = TaskState::Idle;
        s.changes.insert(ID.into(), slot(json!([lane_after()])));
        s.restore_folder(ID, &lane, cx).detach();
    });
    cx.run_until_parked();
    assert!(mock.calls_to("harness_root_restore").is_empty());
}

fn lane_after() -> Value {
    lane("client", 13, false)
}

/// Un serveur MCP écrit sans carte : le dossier le dit, nomme l'outil et n'offre aucune annulation.
#[gpui_kit::test]
fn dev_ins_96_un_appel_mcp_se_voit_sous_son_dossier_sans_annulation(cx: &mut TestAppContext) {
    let mut client = lane("client", 12, false);
    client["files"] = json!([]);
    let seen = |file: &str, partial: bool| json!({"server": "fichiers", "tool": "edit", "files": [file], "partial": partial});
    client["observed"] = json!([seen("a.txt", false), seen("a.txt", false), seen("b.txt", true)]);
    let (window, _, _) = open(cx, json!([client, lane("docs", 20, false)]));
    cx.update_window(window, |_, w, cx| with_language(Language::French, || {
        w.refresh();
        w.render_frame(cx);
        assert!(label(w, ("folder-lane-name", 0)).ends_with("Aucun changement de l’agent"));
        assert_eq!(label(w, ("folder-observed", 0)), "Pendant un appel MCP · fichiers/edit : a.txt, b.txt (liste incomplète)");
        assert!(w.try_find(("folder-undo", 0usize)).is_none());
        assert!(w.try_find(("folder-undo", 1usize)).is_some());
        assert!(w.try_find(("folder-observed", 100usize)).is_none());
    })).unwrap();
}

/// Après une relance, plus aucun reçu : la ligne montre encore la PR du dossier et l'ouvre.
#[gpui_kit::test]
fn dev_ins_96_la_pr_d_un_dossier_se_voit_encore_apres_une_relance(cx: &mut TestAppContext) {
    let (window, store, _) = open(cx, json!([lane("client", 12, false), lane("docs", 20, false)]));
    let shown = |cx: &mut TestAppContext, at: usize| cx.update_window(window, |_, w, cx| {
        w.refresh();
        w.render_frame(cx);
        [("folder-published", at), ("folder-open-pr", at)].map(|id| w.try_find(id).map(|n| n.label().unwrap_or_default().to_string()))
    }).unwrap();
    assert_eq!(shown(cx, 0), [None, None]);
    cx.update(|cx| {
        let key = format!("inser.agents.folderPrs.{}.{ID}", store.read(cx).draft_profile());
        set_storage(cx, Storage::memory());
        inser_agents::persist::storage(cx).set_json(&key, &json!({ "x-client": {
            "pr": { "host": "github.com", "owner": "acme", "repo": "client", "number": 3 }, "url": "https://github.com/acme/client/pull/3", "title": "t", "state": "OPEN",
            "isDraft": true, "baseRef": "main", "headRef": "f", "headSha": "a".repeat(40), "headOwner": "acme", "account": "a", "observedAtMs": 1,
        }, "x-docs": {
            "pr": { "host": "gitlab.com", "owner": "acme", "repo": "docs", "number": 5 }, "url": "https://gitlab.com/acme/docs/-/merge_requests/5", "title": "t", "state": "OPEN",
            "isDraft": true, "baseRef": "main", "headRef": "f", "headSha": "a".repeat(40), "headOwner": "acme", "account": "a", "observedAtMs": 1,
        } })).unwrap();
        // Une fenêtre neuve n'a rien en mémoire.
        inser_agents::review::delivery::Deliveries::global(cx).update(cx, |d, _| *d = Default::default());
    });
    let said = |a: &str, b: &str| [Some(a.to_string()), Some(b.to_string())];
    assert_eq!(shown(cx, 0), said("Pull request acme/client#3", "Open the pull request of client on GitHub"));
    assert_eq!(shown(cx, 1), said("Merge request acme/docs!5", "Open the merge request of docs on GitLab"));
}
