use gpui_kit::test::TestWindowExt as _;
use inser_agents::harness::core::{DevRunning, DevStatus, HarnessKind};
use inser_agents::harness::source::{HarnessSource, HarnessSourceModel, PreparedSource, Ready};
use inser_agents::harness::{TaskState, TaskView};
use inser_agents::store::{EngineOp, EngineSetup};
use inser_core::harness::ServiceSummary;
use inser_core::harness::service::{Mode, Owner, ServiceView};
use inser_core::i18n::{Language, with_language};

use super::super::HarnessPage;
use super::shared_profile;

fn status() -> DevStatus {
    DevStatus {
        choice: HarnessSource::Dev,
        active: HarnessSource::Dev,
        build: Some("0.0.2+bbbbbbb".into()),
        linked: true,
        builder: None,
        running: Some(DevRunning { source: HarnessSource::Dev, build: "0.0.2+a161c85".into(), dirty: true }),
        waiting: None,
        trouble: None,
    }
}

#[gpui_kit::test]
fn la_ligne_n_existe_que_dans_une_build_qui_offre_le_choix(cx: &mut gpui_kit::TestAppContext) {
    crate::test_support::fresh(cx);
    let (_, cx) = cx.add_window_view(HarnessPage::new);
    let label = |cx: &mut gpui_kit::VisualTestContext, id: &'static str, language: Language| {
        cx.update(|w, cx| {
            with_language(language, || w.render_frame(cx));
            w.try_find(id).map(|b| b.label().unwrap_or_default().to_owned())
        })
    };
    for id in ["harness-source-choice", "harness-source-running"] {
        assert_eq!(label(cx, id, Language::English), None, "{id}");
    }
    let model = cx.update(|_, cx| HarnessSourceModel::global(cx));
    model.update(cx, |m, cx| m.on_status(status(), cx));
    assert_eq!(label(cx, "harness-source-choice", Language::English).as_deref(), Some("Harness source"));
    assert_eq!(label(cx, "harness-source-running", Language::English).as_deref(), Some("Running · Dev 0.0.2+a161c85 · built with local changes"));

    // Une nouvelle build : la ligne la dit, avec son bouton.
    model.update(cx, |m, cx| m.on_status(DevStatus { waiting: Some(HarnessSource::Dev), ..status() }, cx));
    assert_eq!(label(cx, "harness-source-waiting", Language::English).as_deref(), Some("A new Dev build is ready: 0.0.2+bbbbbbb."));
    assert_eq!(label(cx, "harness-source-use", Language::English).as_deref(), Some("Use the new Dev build"));
    // Dev choisi pendant la première compilation : ni silence, ni harness déclaré absent.
    let first = DevStatus {
        active: HarnessSource::Latest,
        linked: false,
        build: None,
        running: Some(DevRunning { source: HarnessSource::Latest, build: "0.0.2+0c89134".into(), dirty: false }),
        ..status()
    };
    model.update(cx, |m, cx| m.on_status(first, cx));
    assert_eq!(label(cx, "harness-source-running", Language::French).as_deref(), Some("En service · Dernière 0.0.2+0c89134"));
    assert!(label(cx, "harness-source-missing", Language::French).is_some_and(|l| l.contains("make dev-harness")));
}

/// Une mise à jour de moteur retient le bouton de la confirmation ; il revient dès qu'elle finit,
/// sans rouvrir la confirmation.
#[gpui_kit::test]
fn la_confirmation_revient_quand_la_mise_a_jour_de_moteur_finit(cx: &mut gpui_kit::TestAppContext) {
    let store = crate::test_support::fresh(cx);
    let (page, cx) = cx.add_window_view(HarnessPage::new);
    let model = cx.update(|_, cx| HarnessSourceModel::global(cx));
    model.update(cx, |m, cx| {
        m.on_status(status(), cx);
        m.ready = Some(Ready { prepared: PreparedSource::latest("0.0.2+0c89134"), turns: 0 });
    });
    // Un agent démarre aussi : un clic qui atteint la confirmation la met à jour (1 agent).
    let task = TaskView {
        task_id: "desk-tour".into(), repo: "/tmp".into(), engine: "claude".into(), account: None,
        instance: "claude".into(), isolation: None, state: TaskState::Running, error: None,
    };
    store.update(cx, |s, cx| {
        s.setup.insert("claude".into(), EngineSetup { op: Some(EngineOp::Update), ..Default::default() });
        s.tasks.insert(task.task_id.clone(), task);
        cx.notify();
    });
    let click = |cx: &mut gpui_kit::VisualTestContext| {
        let held = cx.update(|w, cx| {
            w.render_frame(cx);
            let held = w.try_find("harness-source-ready-updating").is_some();
            w.click("harness-source-confirm", cx);
            held
        });
        cx.run_until_parked();
        (held, model.read_with(cx, |m, _| m.ready.as_ref().map(|r| r.turns)))
    };
    assert_eq!(click(cx), (true, Some(0)), "retenu : le clic n'atteint rien");
    store.update(cx, |s, cx| {
        s.setup.clear();
        cx.notify();
    });
    assert_eq!(click(cx), (false, Some(1)), "revenu : le clic atteint la confirmation");
    // « Continuer » choisi : le bouton attend, la préparation reste.
    let view = ServiceView { incompatible: None, mode: Ok(Mode::Persistent), owner: Owner::Absent, interrupted: None, uncertain: Vec::new(), last_failure: None, stopped: false };
    page.update(cx, |p, _| p.service.summary = Some(Ok(ServiceSummary { view, available: true, bound_running: false, host: None })));
    assert_eq!(click(cx), (false, Some(1)));
}

#[test]
fn la_ligne_dit_ce_qui_protege_le_profil_commun() {
    assert!(shared_profile(HarnessKind::Kernel).contains("refuses a newer journal schema"));
    assert!(with_language(Language::French, || shared_profile(HarnessKind::Kernel)).contains("schéma de journal plus récent"));
    assert!(shared_profile(HarnessKind::Bash).contains("does not check"));
}
