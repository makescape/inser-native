//! TestPlatform GPUI, dépôt jetable et environnement Git isolé. Aucun événement système.

use super::*;
use crate::git::GitPanel;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Bounds, Role, ScrollDelta, TestAppContext, WindowBounds, WindowOptions, point, px, size};
use inser_core::backend::local::LocalBackend;
use std::path::PathBuf;

/// Lancer le test dans un processus isolé pour écarter toute configuration Git héritée,
/// en particulier GIT_DIR, sans modifier l'environnement des autres tests du binaire.
fn sandbox() -> Option<PathBuf> {
    const CHILD: &str = "INSER_COMMIT_TEST_DIR";
    if let Some(dir) = std::env::var_os(CHILD) {
        let path = PathBuf::from(dir).join("test-repository");
        std::fs::create_dir(&path).unwrap();
        return Some(path);
    }
    let dir = std::env::temp_dir().join(format!("inser-commit-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            child.env_remove(name);
        }
    }
    let result = child
        .args([std::thread::current().name().unwrap(), "--exact", "--nocapture"])
        .env(CHILD, &dir)
        .env("INSER_DATA_DIR", &dir)
        .env("INSER_SSH_HOME", &dir)
        .env("INSER_HARNESS", "mock")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join("no-user-config"))
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "init.defaultBranch")
        .env("GIT_CONFIG_VALUE_0", "main")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output();
    std::fs::remove_dir_all(&dir).unwrap();
    let out = result.unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    None
}

#[gpui_kit::test]
fn compteur_validation_relecture_et_brouillon_suivant(cx: &mut TestAppContext) {
    let Some(path) = sandbox() else { return };
    // Le runtime Tokio du backend réveille GPUI depuis ses propres fils.
    cx.executor().allow_parking();
    let key = FileKey::local(path.to_str().unwrap());
    let (window, panel, model, core) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        CoreHandle::init(inser_ui::core::paths(), cx).unwrap();
        let core = CoreHandle::get(cx);
        WorkspaceHandle::init(cx);
        WorkspaceHandle::get(cx).update(cx, |ws, _| {
            ws.folders.push(Folder {
                id: 1,
                root: key.clone(),
                name: "test".into(),
                status: FolderStatus::Mounted,
                remote: None,
                error: None,
            })
        });
        let model = GitHandle::get(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: Default::default(),
                size: size(px(240.), px(450.)),
            })),
            ..Default::default()
        };
        let (window, panel) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| GitPanel::new(w, cx))).unwrap();
        (window, panel, model, core)
    });
    let runtime = core.runtime();
    runtime.block_on(inser_core::git::init(&LocalBackend, &path)).unwrap();
    let stage = |text: &str| {
        std::fs::write(path.join("a.txt"), text).unwrap();
        runtime.block_on(inser_core::git::stage(&LocalBackend, &path, &["a.txt".into()])).unwrap();
    };
    stage("one");
    model.update(cx, |m, cx| {
        let repo = GitRepo { machine: key.machine.clone(), root: key.path.clone(), name: "test".into(), folder_id: 1 };
        m.discoveries.insert(1, FolderDiscovery { phase: DiscoveryPhase::Repos, repos: vec![repo], message: None });
        m.set_repos(cx);
        m.refresh(None, cx);
    });
    let render = |cx: &mut TestAppContext| {
        // Les processus Git utilisent le runtime de Core, indépendant de l'horloge de GPUI.
        let start = std::time::Instant::now();
        loop {
            cx.run_until_parked();
            if model.read_with(cx, |m, _| m.busy.is_none() && m.inflight.is_empty()) {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "Git ne répond pas");
            std::thread::sleep(Duration::from_millis(5));
        }
        cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    };
    render(cx);
    assert!(model.read_with(cx, |m, _| m.can_write_or_commit() && !m.can_commit()));
    cx.update_window(window, |_, w, cx| {
        assert_eq!(w.find("git-branch").label(), Some("main"));
        let button = w.find("git-commit");
        assert_eq!(button.role(), Some(Role::Button));
        assert_eq!(button.label(), Some("Commit 1 file"));
        assert_eq!(button.disabled(), Some(true));
        panel.update(cx, |panel, cx| panel.focus_message(w, cx));
        w.input("Résumé", cx);
    })
    .unwrap();
    render(cx);
    cx.update_window(window, |_, w, _| {
        let button = w.find("git-commit");
        assert!(button.visible() && button.disabled() != Some(true));
        assert!(button.description().unwrap().contains("main"));
        assert_eq!(w.find("git-subject-count").label(), Some("6 characters in the subject"));
        assert!(w.find("git-commit-hint").bounds().top() >= button.bounds().bottom());
    })
    .unwrap();
    inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
        panel.update(cx, |_, cx| cx.notify());
        render(cx);
        cx.update_window(window, |_, w, _| {
            assert_eq!(w.find("git-commit").label(), Some("Valider 1 fichier"));
            assert_eq!(w.find("git-subject-count").label(), Some("6 caractères dans le titre"));
            assert!(w.find("git-commit-hint").label().unwrap().contains("ligne vide"));
        })
        .unwrap();
    });
    // Un clic issu d'une ancienne trame ne valide pas un nouveau texte.
    model.update(cx, |m, cx| {
        let shown = m.submission().unwrap();
        m.set_commit_message("Another message".into(), cx);
        m.submit(shown, cx);
        assert!(m.busy.is_none() && !m.output.as_ref().unwrap().ok);
        m.set_commit_message("Résumé".into(), cx);
    });
    render(cx);
    // Même chemin, même compteur, contenu différent depuis le dernier rendu.
    stage("two");
    cx.update_window(window, |_, w, cx| {
        w.press(&inser_ui::keys::keystrokes_for("ctrl-enter", cfg!(target_os = "macos")), cx);
    })
    .unwrap();
    render(cx);
    assert_eq!(model.read_with(cx, |m, _| m.commit_message.clone()), "Résumé");
    cx.simulate_window_resize(window, size(px(160.), px(330.)));
    render(cx);
    cx.update_window(window, |_, w, cx| {
        assert_eq!(w.viewport_size(), size(px(160.), px(330.)));
        assert!(w.find("git-commit").bounds().size.width <= px(160.));
        assert_eq!(w.find("git-output-title").label(), Some("Commit failed"));
        let feedback = w.find("git-output-text");
        assert!(feedback.visible());
        assert!(feedback.label().unwrap().contains("Draft kept."));
        assert!(feedback.label().unwrap().contains("index changed"));
        w.scroll("git-commit-hint", ScrollDelta::Pixels(point(px(0.), px(-600.))), cx);
    })
    .unwrap();
    render(cx);
    cx.update_window(window, |_, w, cx| {
        let files = w.find("git-files");
        assert!(files.bounds().size.height >= px(52.) && files.bounds().bottom() <= px(330.), "{:?}", files.bounds());
        w.scroll("git-output-title", ScrollDelta::Pixels(point(px(0.), px(600.))), cx);
    })
    .unwrap();
    render(cx);
    cx.update_window(window, |_, w, cx| {
        assert!(w.find("git-commit").visible());
        w.click("git-commit", cx);
    })
    .unwrap();
    model.update(cx, |m, cx| {
        assert!(m.committing_here());
        m.commit(cx); // La seconde activation ne crée pas une deuxième opération.
        m.set_commit_message("Next".into(), cx);
    });
    render(cx);
    assert_eq!(model.read_with(cx, |m, _| m.commit_message.clone()), "Next");
    cx.update_window(window, |_, w, _| {
        assert_eq!(w.find("git-output-title").label(), Some("Commit completed"));
        assert_eq!(w.find("git-commit").disabled(), Some(true));
        assert_eq!(w.find("git-subject-count").label(), Some("4 characters in the subject"));
    })
    .unwrap();
    let out = std::process::Command::new("git").current_dir(path).args(["log", "--format=%s"]).output().unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "Résumé");
}
