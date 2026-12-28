//! US14 · T072 : la nouvelle session préremplie ne démarre qu'après la revalidation au clic et
//! son propre envoi ; un brouillon occupé n'est jamais remplacé ; un seul démarrage.

use std::rc::Rc;

use gpui_kit::AppContext as _;
use gpui_kit::test::TestWindowExt as _;
use inser_agents::compose::drafts::{Draft, DraftsStore, NEW_DRAFT, empty_draft};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::review::actions::correction::{
    Blocked, CorrectionKey, Destination, PrCorrections, Rechecker, Selection, Stage, candidates, prepare,
};
use inser_agents::compose::drafts::correction::CorrectionBase;
use inser_core::session_panel::pr_discussions::{Anchor, DiffSide, DiscussionKey, DiscussionReport, ReviewThread, Source};
use inser_core::session_panel::pr_link::PrRef;

use super::prefill_new_session;

const HEAD: &str = "1212ccc0ffee1212ccc0ffee1212ccc0ffee1212";
const PROJECT: &str = "C:/Projets/inser";

fn report() -> DiscussionReport {
    let pr = PrRef::github("kev", "app", 12).unwrap();
    let mut r = DiscussionReport::unread(DiscussionKey::new(pr, "synth-user", HEAD).unwrap(), 1);
    r.threads = Source {
        items: vec![ReviewThread {
            id: "open".into(),
            comment_id: Some(1),
            url: "https://github.com/kev/app/pull/12#discussion_r1".into(),
            author: Some("reviewer".into()),
            path: "src/a.rs".into(),
            path_changed: false,
            file_level: false,
            resolved: false,
            outdated: false,
            resolved_by: None,
            current: Some(Anchor { start_line: None, line: Some(6), side: DiffSide::Right, commit: None }),
            original: None,
            excerpt: String::new(),
            body: "Rename `x`.".into(),
            comments: 1,
            last_at_ms: None,
            last_author: None,
            carried: false,
        }],
        pages: 1,
        gap: None,
    };
    r.general = Source { items: Vec::new(), pages: 1, gap: None };
    r.verdicts = Source { items: Vec::new(), pages: 1, gap: None };
    r
}

fn answer(result: Result<(), Blocked>) -> Rechecker {
    Rc::new(move |_, _| Some(gpui_kit::Task::ready(result.clone())))
}

#[gpui_kit::test]
fn correction_nouvelle_session_revalidee_puis_un_seul_demarrage(cx: &mut gpui_kit::TestAppContext) {
    nouvelle_session(cx, false);
}

/// DEV-INS-144 : le même parcours sous Bash, dans une copie Git faite par Bash.
#[gpui_kit::test]
fn correction_nouvelle_session_sous_bash(cx: &mut gpui_kit::TestAppContext) {
    nouvelle_session(cx, true);
}

fn nouvelle_session(cx: &mut gpui_kit::TestAppContext, bash: bool) {
    let mock = MockHarness::new(MockOptions::instant());
    let settle = |cx: &mut gpui_kit::TestAppContext| {
        for _ in 0..4 {
            cx.run_until_parked();
            mock.settle();
        }
        cx.run_until_parked();
    };
    let (window, store) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        inser_ui::mode::AppMode::set_agents(cx, true);
        inser_agents_ui::init(cx);
        crate::init(cx);
        DraftsStore::global(cx).update(cx, |d, cx| {
            d.save_delay = std::time::Duration::ZERO;
            d.load(cx);
        });
        let (window, view) =
            gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| crate::AgentsView::new(w, cx))).unwrap();
        (window, view.read(cx).store().clone())
    });
    settle(cx);
    store.update(cx, |s, _| {
        s.nav_open = false;
        s.context_open = false;
        if bash {
            use inser_agents::harness::core::{HarnessKind, Launched};
            (s.bash, s.rpc_protocol) = (true, Some(4));
            s.harness_launch = Some(Launched { kind: HarnessKind::Bash, version: None, bash: true, notice: None });
        }
        // La correction reste rattachée à sa session d’origine pendant le démarrage.
        s.tasks.insert("tache".into(), serde_json::from_value(serde_json::json!({
            "taskId": "tache", "repo": PROJECT, "engine": "codex", "state": "idle"
        })).unwrap());
    });
    if bash {
        // Bash décrit le dossier lui-même, jamais une copie.
        mock.set_override("harness_folder_kind", Some(std::sync::Arc::new(|_, _| {
            Box::pin(async { Ok(serde_json::json!({ "kind": "folder", "branch": "main" })) })
        })));
    }
    let profile = store.read_with(cx, |s, _| s.draft_profile());
    assert_eq!(profile.starts_with("bash-"), bash, "{profile}");
    let pr = PrRef::github("kev", "app", 12).unwrap();
    let key = CorrectionKey::new(pr, "synth-user", "tache", &profile, "local", HEAD).unwrap();
    let r = report();
    let c = candidates(&key, None, Some(&r));
    let mut s = Selection::new(key.clone());
    s.toggle("thread:open");
    let base = CorrectionBase {
        pr_label: "kev/app#12".into(),
        pr_url: "https://github.com/kev/app/pull/12".into(),
        head_sha: HEAD.into(),
        head_ref: "inser/task-c".into(),
        base_ref: "main".into(),
        account: "synth-user".into(),
    };
    let p = prepare(&key, base, &c, &s, Destination::NewSession { project: PROJECT.into() }).unwrap();
    let corrections = cx.update(PrCorrections::global);
    corrections.update(cx, |c, _| c.ledger.keep(p.clone())).unwrap();
    let drafts = cx.update(DraftsStore::global);

    // Un brouillon occupé n'est jamais remplacé.
    drafts.update(cx, |d, cx| d.set_draft(NEW_DRAFT, Draft::text("mon texte"), cx));
    let refused = cx.update(|cx| prefill_new_session(&p.id, cx));
    assert!(refused.is_err_and(|e| e.starts_with("This draft already has text")));
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT).text), "mon texte");
    drafts.update(cx, |d, cx| d.set_draft(NEW_DRAFT, empty_draft(), cx));

    // Préremplie sur le projet de la session ; rien ne démarre.
    cx.update(|cx| prefill_new_session(&p.id, cx)).unwrap();
    settle(cx);
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT).text), p.outgoing());
    assert_eq!(store.read_with(cx, |s, _| s.draft_repo.clone()).as_deref(), Some(PROJECT));
    assert!(matches!(corrections.read_with(cx, |c, _| c.ledger.record(&p.id).unwrap().stage.clone()), Stage::Prefilled { .. }));
    assert!(mock.calls_to("harness_start").is_empty());

    let press = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.press("enter", cx);
        })
        .unwrap();
        settle(cx);
    };
    let refusal = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.find("goal-refusal").label().unwrap_or_default().to_string()
        })
        .unwrap()
    };
    let announced = cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.find("quick-start-announce").label().unwrap_or_default().to_string()
    }).unwrap();
    assert!(announced.starts_with("The agent will work in its own worktree of inser"), "{announced}");
    // Aucun relecteur : la revalidation est improuvable, le départ est bloqué avec le motif.
    press(cx);
    assert!(refusal(cx).starts_with("Can’t check the pull request again"), "{}", refusal(cx));
    assert!(mock.calls_to("harness_start").is_empty());
    // La tête a changé : refus, rien ne démarre.
    corrections.update(cx, |c, _| c.set_rechecker(answer(Err(Blocked::HeadChanged { from: HEAD.into(), to: "3434ddd0ffee3434ddd0ffee3434ddd0ffee3434".into() }))));
    press(cx);
    assert!(refusal(cx).starts_with("The pull request moved from 1212ccc to 3434ddd"), "{}", refusal(cx));
    assert!(mock.calls_to("harness_start").is_empty());
    // Le projet change après le clic, pendant la lecture de la forge.
    let (release, waiting) = futures::channel::oneshot::channel::<()>();
    let pending = std::cell::RefCell::new(Some(waiting));
    corrections.update(cx, |c, _| c.set_rechecker(Rc::new(move |_, cx| {
        let reply = pending.borrow_mut().take()?;
        Some(cx.foreground_executor().spawn(async move {
            reply.await.unwrap();
            Ok(())
        }))
    })));
    press(cx);
    store.update(cx, |s, _| s.draft_repo = Some("C:/Projets/autre".into()));
    release.send(()).unwrap();
    settle(cx);
    assert!(mock.calls_to("harness_start").is_empty());
    assert!(refusal(cx).contains("draft or session changed"));
    store.update(cx, |s, cx| { s.draft_repo = Some(PROJECT.into()); cx.notify(); });
    settle(cx);
    // Revalidée : un seul démarrage, la demande y est citée telle quelle.
    corrections.update(cx, |c, _| c.set_rechecker(answer(Ok(()))));
    press(cx);
    settle(cx);
    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1, "{starts:?}");
    assert_eq!((&starts[0]["placement"], &starts[0]["repo"]), (&"worktree".into(), &PROJECT.into()));
    assert!(starts[0]["consigne"].as_str().is_some_and(|t| t.contains(&p.id) && t.contains("> Rename `x`.")), "{}", starts[0]);
    let record = corrections.read_with(cx, |c, _| c.ledger.record(&p.id).cloned()).unwrap();
    assert_eq!(record.sends, 1);
    assert!(matches!(record.stage, Stage::Admitted { .. }));
    // Le même texte remis dans le brouillon ne repart pas.
    store.update(cx, |s, cx| s.new_session(Some(PROJECT.into()), cx));
    drafts.update(cx, |d, cx| d.set_draft(NEW_DRAFT, Draft::text(p.outgoing()), cx));
    settle(cx);
    press(cx);
    assert!(refusal(cx).starts_with("This correction was already sent"), "{}", refusal(cx));
    assert_eq!(mock.calls_to("harness_start").len(), 1);
    assert!(mock.calls_to("harness_publish_changes").is_empty());
}

#[test]
fn crs_a01_dossiers_sur_volumes_simules() {
    use inser_agents::new_session::roots::{ProbeError, RootHost, RootIdentity};
    let project = "/src/App";
    let picked = "/src/app";
    for (other, expected) in [(Some((1, 2)), project), (Some((1, 3)), picked), (Some((2, 2)), picked), (None, picked)] {
        let path = super::picked_project(picked.into(), project, |p| Ok(RootIdentity {
            host: RootHost::Local, canonical: p.to_lowercase(), repository: None,
            file_id: if p == project { Some((1, 2)) } else { other },
        }));
        assert_eq!(path.unwrap(), expected);
    }
    assert_eq!(super::picked_project(picked.into(), project, |_| Err(ProbeError::Unreadable)), Err(ProbeError::Unreadable));
    assert_eq!(super::picked_project(project.into(), project, |_| unreachable!()).unwrap(), project);
}
