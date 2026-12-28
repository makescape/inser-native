use super::*;
use crate::review::folder::matches_creation;
use crate::harness::{HarnessStatus, JournalEvent, Placement, SessionProtocols, VerifiedSessionFolder};
use crate::review::test_env::*;
use gpui_kit::TestAppContext;
use serde_json::json;

#[test]
fn dev_ins_182_le_dossier_est_atteste_par_un_bash_rpc4_disponible_uniquement() {
    let offered = |version: &str, rpc: u32, available: bool, protocol| {
        let h: HarnessStatus = serde_json::from_value(json!({
            "version": version, "available": available, "rpcProtocol": rpc,
            "verifiedSessionFolderProtocol": protocol,
        })).unwrap();
        SessionProtocols::from_status(&h).verified_session_folder_protocol == Some(1)
    };
    assert!(offered("orcharness-bash 1", 4, true, json!(1)));
    assert!(!offered("orcharness-bash 1", 3, true, json!(1)));
    assert!(!offered("orcharness-bash 1", 4, false, json!(1)));
    assert!(!offered("orcharness-kernel 1", 4, true, json!(1)));
    for p in [json!("1"), json!(null), json!(true), json!(2)] {
        assert!(!offered("orcharness-bash 1", 4, true, p));
    }
    assert!(serde_json::from_value::<VerifiedSessionFolder>(json!("/projet")).is_err());
}

#[test]
fn dev_ins_182_ni_autre_session_ni_dossier_deduit_du_projet() {
    let mut event = JournalEvent {
        kind: "task.created".into(), task_id: "t".into(), seq: 4, ts_ms: 20, turn: None,
        payload: json!({"repo":"/projet", "inPlace":true, "worktree":null, "base":null}).as_object().unwrap().clone(),
    };
    let mut reply = VerifiedSessionFolder {
        task_id: "t".into(), created: 4, created_ms: 20, origin: "/projet".into(),
        folder: "/projet".into(), identity: "1:2:3".into(),
    };
    let valid = |e: &JournalEvent, r: &VerifiedSessionFolder| matches_creation("t", "/projet", e, r);
    assert!(valid(&event, &reply));
    for r in [
        VerifiedSessionFolder { task_id: "autre".into(), ..reply.clone() },
        VerifiedSessionFolder { created: 3, ..reply.clone() },
        VerifiedSessionFolder { created_ms: 19, ..reply.clone() },
        VerifiedSessionFolder { identity: String::new(), ..reply.clone() },
        VerifiedSessionFolder { origin: "/ailleurs".into(), ..reply.clone() },
        VerifiedSessionFolder { folder: "/ailleurs".into(), ..reply.clone() },
    ] {
        assert!(!valid(&event, &r));
    }
    event.payload.insert("inPlace".into(), json!(false));
    event.payload.insert("base".into(), json!("revision"));
    event.payload.insert("worktree".into(), json!("/copie"));
    assert!(!valid(&event, &reply));
    reply.folder = "/copie".into();
    assert!(valid(&event, &reply));
    for p in ["", "/", "/autre/../copie", "./copie", "/projet//copie", "/copie\n", "C:\\copie"] {
        event.payload.insert("worktree".into(), json!(p));
        reply.folder = p.into();
        assert!(!valid(&event, &reply));
    }
    event.payload.insert("worktree".into(), json!("/copie"));
    reply.folder = "/copie".into();
    event.payload.insert("truncated".into(), json!("…"));
    assert!(!valid(&event, &reply));
}

#[gpui_kit::test]
async fn dev_ins_182_aucun_transfert_entre_un_relais_et_un_terminal_local(cx: &mut TestAppContext) {
    let s = fresh_with(cx, options());
    let task = session(&s, cx, "/projet", Placement::Folder).await;
    let tabs = cx.update(ReviewTabs::global);
    let terms = cx.update(TaskTerminals::global);
    let id = tabs.update(cx, |t, cx| t.open_terminal(&task, cx));
    terms.update(cx, |t, cx| t.start(id, &task, 80, 24, cx));
    settle(cx);
    // Sans Core, un refus de lancement n'a pas de sortie sélectionnable.
    // Un shell ayant fini, en revanche, conserve sa sortie jusqu'au changement d'hôte.
    terms.update(cx, |t, cx| {
        assert!(matches!(t.views.get(&id), Some(TermView::Error { .. })));
        assert!(!t.can_interact(id, &task, cx));
        t.set_view(id, Some(TermView::Exited { folder: "/projet".into(), code: Some(1) }), cx);
    });
    assert!(terms.read_with(cx, |t, cx| t.can_interact(id, &task, cx)));
    s.update(cx, |s, cx| {
        s.bash = true;
        s.rpc_protocol = Some(4);
        s.session_protocols.verified_session_folder_protocol = Some(1);
        s.epoch += 1;
        cx.notify();
    });
    settle(cx);
    cx.update(|cx| {
        assert!(!ReviewTab::Terminal { id }.offered(cx));
        assert!(LocalTerminal::for_task(&task, cx).is_none());
        assert!(!terms.read(cx).can_interact(id, &task, cx));
        assert!(terms.read(cx).terminals_of(&task).is_empty());
        assert!(!tabs.read(cx).tabs(&task).open.contains(&ReviewTab::Terminal { id }));
    });
}
