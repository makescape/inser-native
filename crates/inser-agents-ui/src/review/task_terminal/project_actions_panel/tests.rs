//! US20 · T104 : contenu du panneau, gestes proposés, sélecteurs et langues.

use super::*;
use gpui_kit::{Bounds, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_agents::review::terminals::project_actions::DepReason;
use inser_core::i18n::{Language, with_language};

/// Recette de la vue rendue (arbre d'accessibilité d'une fenêtre de test) sur la fixture :
/// libellés, gestes proposés, arrêt ciblé et accord d'une nouvelle version.
#[gpui_kit::test]
fn project_actions_panel_renders_the_fixture(cx: &mut TestAppContext) {
    let (window, store) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        let (store, seeded) = fixture(cx);
        seeded.detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(720.0)) })),
            ..Default::default()
        };
        let s = store.clone();
        let (window, _) = gpui_kit::open_window(options, cx, move |_, cx| cx.new(|cx| ProjectActionsPanel::with_actions(FIXTURE_TASK, s, cx))).unwrap();
        (window, store)
    });
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("project-actions-title").label(), Some("Project actions"));
        assert_eq!(w.find("project-actions-copy").label(), Some("Copy: /Users/dev/.inser/worktrees/app-essai-b"));
        assert_eq!(w.find("project-action-command-setup").label(), Some(". $ bun install --frozen-lockfile"));
        assert_eq!(w.find("project-action-retry-test").label(), Some("Retry · Unit tests"));
        assert_eq!(w.find("project-action-status-test").label(), Some("Failed · 3.2 s · exit code 1"));
        assert_eq!(w.find("project-action-blocked-e2e").label(), Some("Blocked: “test” did not succeed. Retry it first."));
        assert_eq!(w.find("project-action-approve-lint").label(), Some("Approve new version · Lint"));
        assert_eq!(w.find("project-action-approve-cleanup").label(), Some("Approve · Stop containers"));
        assert_eq!(w.find("project-action-status-serve").label(), Some("Running"));
        w.click("project-action-stop-serve", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let serve = store.read_with(cx, |a, _| a.copies[FIXTURE_TASK].ledger.last_run("/Users/dev/.inser/worktrees/app-essai-b", "serve").map(|r| r.state));
    assert_eq!(serve, Some(RunState::Stopped));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("project-action-retry-serve").label(), Some("Retry · Dev server"));
        w.click("project-action-approve-lint", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find("project-actions-title").label(), Some("Actions du projet"));
            assert_eq!(w.find("project-action-run-lint").label(), Some("Lancer · Lint"));
            assert_eq!(w.find("project-action-approval-lint").label(), Some("Approuvée pour ce projet"));
            assert_eq!(w.find("project-action-status-test").label(), Some("Échec · 3,2 s · code 1"));
        });
    })
    .unwrap();
}

fn spec(id: &str, kind: StepKind, trigger: StepTrigger) -> ActionSpec {
    ActionSpec {
        id: id.into(),
        label: format!("Étape {id}"),
        kind,
        trigger,
        depends_on: vec![],
        fingerprint: format!("f-{id}"),
        command: vec!["bin/outil".into(), "--nom".into(), "deux mots".into(), String::new()],
        cwd: "web".into(),
        timeout_secs: 90,
    }
}

fn run(id: &str, state: RunState, owner: &str) -> RunRecord {
    RunRecord {
        run_id: format!("1-{id}"),
        copy: "/p/wt/a".into(),
        action_id: id.into(),
        kind: StepKind::Setup,
        fingerprint: format!("f-{id}"),
        trigger: StepTrigger::Manual,
        event: "m".into(),
        attempt: 2,
        state,
        owner: owner.into(),
        pid: Some(7),
        marker: Some(7),
        started_ms: 0,
        ended_ms: None,
        duration_ms: Some(65_000),
        code: Some(3),
        output: (1..=20).map(|i| format!("ligne {i}")).collect::<Vec<_>>().join("\n"),
        truncated: false,
        note: None,
    }
}

fn step(spec: ActionSpec, approval: ApprovalState, last: Option<RunRecord>, gate: Result<(), Blocked>) -> StepView {
    StepView { spec, approval, last, gate, no_attempt: false }
}

#[test]
fn project_actions_rows_offer_only_permitted_gestures() {
    let setup = spec("setup", StepKind::Setup, StepTrigger::Create);
    let steps = vec![
        step(setup.clone(), ApprovalState::Missing, None, Err(Blocked::NeedsApproval)),
        step(spec("test", StepKind::Test, StepTrigger::Manual), ApprovalState::Approved, None, Err(Blocked::Dependency { id: "setup".into(), reason: DepReason::Failed })),
        step(spec("lint", StepKind::Test, StepTrigger::Manual), ApprovalState::Approved, Some(run("lint", RunState::Failed, "moi")), Ok(())),
        step(spec("serve", StepKind::Run, StepTrigger::Manual), ApprovalState::Approved, Some(run("serve", RunState::Running, "moi")), Err(Blocked::AlreadyRunning { run_id: "1-serve".into() })),
        step(spec("other", StepKind::Run, StepTrigger::Manual), ApprovalState::Approved, Some(run("other", RunState::Running, "ancienne")), Err(Blocked::AlreadyRunning { run_id: "1-other".into() })),
        step(spec("clean", StepKind::Cleanup, StepTrigger::Close), ApprovalState::Approved, Some(run("clean", RunState::ToVerify, "ancienne")), Err(Blocked::NeedsVerification { run_id: "1-clean".into() })),
        step(spec("new", StepKind::Setup, StepTrigger::Manual), ApprovalState::Changed, None, Err(Blocked::DefinitionChanged)),
        step(spec("ok", StepKind::Setup, StepTrigger::Manual), ApprovalState::Approved, Some(run("ok", RunState::Succeeded, "moi")), Ok(())),
    ];
    let mut live = HashMap::new();
    live.insert("1-serve".to_string(), "a\nb\nen direct".to_string());
    let rows = rows(&steps, &live, "moi");
    let actions: Vec<Vec<RowAction>> = rows.iter().map(|r| r.actions.clone()).collect();
    assert_eq!(actions, vec![
        vec![RowAction::Approve],
        vec![],
        vec![RowAction::Retry],
        vec![RowAction::Stop],
        vec![],
        vec![RowAction::Verified],
        vec![RowAction::Approve],
        vec![RowAction::Run],
    ]);
    assert_eq!(rows[1].blocked.as_deref(), Some("Blocked: “setup” did not succeed. Retry it first."));
    assert_eq!(rows[3].run_id.as_deref(), Some("1-serve"));
    assert_eq!(rows[3].output, ["a", "b", "en direct"], "sortie vivante");
    assert_eq!(rows[2].output.len(), OUTPUT_LINES);
    assert_eq!(rows[2].output.last().map(String::as_str), Some("ligne 20"));
    assert_eq!(rows[2].status.as_deref(), Some("Failed · attempt 2 · 1 min 5 s · exit code 3"));
    assert_eq!(rows[0].command, r#"web $ bin/outil --nom "deux mots" """#);
    assert_eq!(rows[0].timeout, "max 1 min 30 s");
    assert_eq!(rows[6].approval_text, "Changed since your approval. Review it again.");
    assert_eq!(RowAction::Approve.label(ApprovalState::Changed), "Approve new version");
    assert_eq!(RowAction::Stop.element_id("serve"), "project-action-stop-serve");
}

#[test]
fn project_actions_rows_in_french() {
    with_language(Language::French, || {
        let steps = vec![step(
            spec("lint", StepKind::Test, StepTrigger::Create),
            ApprovalState::Missing,
            Some(run("lint", RunState::TimedOut, "moi")),
            Err(Blocked::NeedsApproval),
        )];
        let r = &rows(&steps, &HashMap::new(), "moi")[0];
        assert_eq!(r.kind, "Tests");
        assert_eq!(r.trigger, "À la création de la copie");
        assert_eq!(r.approval_text, "Non approuvée. Lecture seule jusqu’à ton accord.");
        let changed = step(
            spec("build", StepKind::Test, StepTrigger::Create),
            ApprovalState::Changed,
            None,
            Err(Blocked::DefinitionChanged),
        );
        assert_eq!(rows(&[changed], &HashMap::new(), "moi")[0].approval_text, "Modifiée depuis ton accord. Relis-la.");
        assert_eq!(r.status.as_deref(), Some("Durée maximale atteinte · tentative 2 · 1 min 5 s · code 3"));
        assert_eq!(RowAction::Retry.label(ApprovalState::Approved), "Relancer");
        assert_eq!(RowAction::Verified.label(ApprovalState::Approved), "Marquer comme vérifiée");
        assert_eq!(format_duration(1_500), "1,5 s");
    });
    assert_eq!(format_duration(1_500), "1.5 s");
    assert_eq!(format_duration(250), "250 ms");
}
