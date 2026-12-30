//! US19 · Quick Start avec des dossiers supplémentaires, sur le harness simulé et des dossiers
//! synthétiques : refus tant que la garde n'est pas levée (annonce absente, puis attribution
//! non prouvée), accès réel montré, retrait au clavier, doublon éliminé, mono-dépôt inchangé.
//! Ces tests ne valident pas le rendu : le coordinateur joue la fixture décrite dans
//! `docs/racines-session.md`.

use super::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, Bounds, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::defaults::TASK_DEFAULTS_KEY;
use inser_agents::harness::mock::{MockHarness, MockOptions, Override};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::DraftSlot;
use inser_core::i18n::{Language, with_language};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

struct Lab {
    _tmp: tempfile::TempDir,
    root: PathBuf,
}

impl Lab {
    fn new() -> Self {
        let tmp = tempfile::tempdir().expect("dossier temporaire");
        let root = tmp.path().canonicalize().unwrap();
        for repo in ["api", "client"] {
            std::fs::create_dir_all(root.join(repo).join(".git")).unwrap();
            std::fs::create_dir_all(root.join(repo).join("src")).unwrap();
            std::fs::write(root.join(repo).join("src/index.rs"), "pub fn version() -> u32 { 1 }\n").unwrap();
        }
        Self { _tmp: tmp, root }
    }

    fn path(&self, rel: &str) -> String {
        self.root.join(rel).to_string_lossy().into_owned()
    }
}

fn settle(cx: &mut TestAppContext, mock: &MockHarness) {
    for _ in 0..4 {
        cx.run_until_parked();
        mock.settle();
    }
    cx.run_until_parked();
}

/// Le mode Agents sur le mock, puis un écran « nouvelle session » du second volet sur `project`.
fn open(cx: &mut TestAppContext, project: &str) -> (AnyWindowHandle, Entity<QuickStart>, MockHarness) {
    open_with(cx, project, false)
}

/// Comme [`open`] ; `compare` installe l'hôte de comparaison simulé (US30) qui propose l'entrée
/// « Comparer des moteurs ».
fn open_with(cx: &mut TestAppContext, project: &str, compare: bool) -> (AnyWindowHandle, Entity<QuickStart>, MockHarness) {
    let mock = MockHarness::new(MockOptions::instant());
    let storage = Storage::memory();
    storage.set_json(TASK_DEFAULTS_KEY, &json!({ "engine": "claude" })).unwrap();
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, storage);
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        inser_ui::mode::AppMode::set_agents(cx, true);
        inser_agents_ui::init(cx);
        crate::init(cx);
        if compare {
            use inser_agents::new_session::comparison::host::{DOUBLE_TRIGGER_VALUE, install_double};
            install_double(cx, comparison::fixture_double(), Some(DOUBLE_TRIGGER_VALUE)).expect("hôte de comparaison simulé");
        }
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(480.0)) })),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::AgentsView::new(w, cx))).unwrap();
    });
    settle(cx, &mock);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.0), px(560.0)) })),
        ..Default::default()
    };
    let (window, quick) = cx.update(|cx| {
        AgentsStore::global(cx).update(cx, |s, cx| s.set_draft_project(DraftSlot::Second, Some(project.into()), cx));
        let (window, quick) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| QuickStart::new(DraftSlot::Second, w, cx))).unwrap();
        (window, quick)
    });
    settle(cx, &mock);
    (window, quick, mock)
}

fn label(w: &mut Window, id: &'static str) -> String {
    w.find(id).label().unwrap_or_default().to_string()
}

#[gpui_kit::test]
fn dev_ins_178_revocation_avant_creation_du_worktree(cx: &mut TestAppContext) {
    let (window, quick, mock) = open(cx, "C:/Projets/inser");
    cx.update(|cx| {
        TaskDefaultsStore::global(cx).update(cx, |d, cx| d.set_workers(true, cx));
        AgentsStore::global(cx).update(cx, |s, cx| {
            s.workers_protocol = Some(1);
            s.stage_worktree(DraftSlot::Second, Some("verger".into()), cx);
        });
    });
    quick.update(cx, |q, _| q.pick_mode(PermissionMode::Auto));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(label(w, "quick-start-announce").contains("Sending creates worktree verger"));
    }).unwrap();
    let reads = mock.calls_to("harness_folder_kind").len();
    mock.set_override("harness_folder_kind", Some(Arc::new(move |_, _| {
        Box::pin(async { Ok(json!({"kind":"worktree","branch":"main","workerWorktree":false})) })
    })));
    enter(cx, window, &quick, &mock, "Relis le filtre");
    assert!(mock.calls_to("harness_folder_kind").len() > reads);
    assert!(mock.calls_to("harness_start").is_empty());
    quick.update(cx, |q, cx| {
        assert_eq!(q.text(cx), "Relis le filtre");
        assert_eq!(q.store.read(cx).staged_worktree(q.slot).map(String::as_str), Some("verger"));
        assert!(!q.launch_pending());
        assert!(!q.can_send(&q.resolution(&q.choice(cx), cx), cx));
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let line = label(w, "quick-start-announce");
        assert!(line.contains("turn Workers off"), "{line}");
    }).unwrap();
}

#[gpui_kit::test]
fn dev_ins_178_les_travailleurs_exigent_un_vrai_worktree_du_coordinateur(cx: &mut TestAppContext) {
    let (window, quick, mock) = open(cx, "C:/Projets/inser");
    cx.update(|cx| {
        TaskDefaultsStore::global(cx).update(cx, |d, cx| d.set_workers(true, cx));
        AgentsStore::global(cx).update(cx, |s, _| s.workers_protocol = Some(1));
    });
    cx.update_window(window, |_, w, cx| {
        quick.update(cx, |q, cx| {
            q.pick_mode(PermissionMode::Auto);
            q.set_text("Relis le filtre", None, w, cx);
        });
    }).unwrap();
    for (found, staged, allowed) in [
        (json!({"kind":"worktree","branch":"main","workerWorktree":true}), false, true),
        (json!({"kind":"folder","reason":"in-place","worktreeOnRequest":true}), false, false),
        (json!({"kind":"folder","reason":"in-place","worktreeOnRequest":true}), true, false),
        (json!({"kind":"worktree","branch":"wt/verger","workerWorktree":false}), false, false),
        (json!({"kind":"worktree","branch":"main"}), false, false),
    ] {
        let observed = found.clone();
        mock.set_override("harness_folder_kind", Some(Arc::new(move |_, _| {
            let found = found.clone();
            Box::pin(async move { Ok(found) })
        })));
        quick.update(cx, |q, cx| {
            q.store.update(cx, |s, cx| s.stage_worktree(q.slot, staged.then(|| "verger".into()), cx));
            q.reread += 1;
            q.read_folder(cx);
        });
        settle(cx, &mock);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let line = label(w, "quick-start-announce");
            quick.update(cx, |q, cx| {
                let mode = q.resolution(&q.choice(cx), cx);
                assert_eq!(mode.mode, Some(PermissionMode::Auto));
                assert_eq!(q.can_send(&mode, cx), allowed, "{observed}, {staged} · {line}");
                assert_eq!(line.contains("Workers allowed"), allowed, "{line}");
                if !allowed {
                    assert!(!line.contains("/wt") && !line.contains("Sending creates"), "{line}");
                    q.submit(w, cx);
                    assert!(!q.launch_pending() && q.refusal.is_none());
                    assert_eq!(q.text(cx), "Relis le filtre");
                }
            });
        }).unwrap();
    }
    assert!(mock.calls_to("harness_start").is_empty());
    cx.update(|cx| TaskDefaultsStore::global(cx).update(cx, |d, cx| d.set_workers(false, cx)));
    quick.update(cx, |q, cx| {
        q.store.update(cx, |s, cx| s.stage_worktree(q.slot, Some("verger".into()), cx));
        assert!(q.can_send(&q.resolution(&q.choice(cx), cx), cx));
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(label(w, "quick-start-announce").contains("Sending creates worktree verger"));
    }).unwrap();
}

/// Aucun moteur n’est connecté. Une réponse écartée ne doit même pas
/// demander au client de lire le dossier nouvellement choisi.
pub(super) fn folder_picker(cx: &mut TestAppContext, project: &str) -> Entity<QuickStart> {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        inser_ui::mode::AppMode::set_agents(cx, true);
        inser_agents_ui::init(cx);
        crate::init(cx);
        AgentsStore::global(cx).update(cx, |s, cx| s.set_draft_project(DraftSlot::Primary, Some(project.into()), cx));
        let (_, quick) = gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| {
            cx.new(|cx| QuickStart::new(DraftSlot::Primary, w, cx))
        }).unwrap();
        quick
    })
}

#[gpui_kit::test]
fn session_roots_late_native_reply_keeps_the_new_project_and_its_draft(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let quick = folder_picker(cx, &lab.path("api"));
    for change in ["project", "host", "intent"] {
        quick.update(cx, |q, cx| {
            q.refusal = None;
            q.add_extra_folder(cx);
        });
        cx.run_until_parked();
        assert!(cx.did_prompt_for_paths());
        quick.update(cx, |q, cx| match change {
            "project" => q.store.update(cx, |s, cx| s.set_draft_project(q.slot, Some(lab.path("client")), cx)),
            "host" => q.store.update(cx, |s, _| s.epoch += 1),
            _ => q.intent += 1,
        });
        cx.simulate_path_prompt_response(|_| Some(vec![lab.root.join("client")]));
        cx.run_until_parked();
        quick.update(cx, |q, cx| {
            assert!(q.roots.extras.is_empty(), "résultat périmé accepté après {change}");
            assert!(q.refusal.is_some());
            assert_eq!(q.store.read(cx).draft_project(q.slot), Some(&lab.path("client")));
        });
    }
}

#[cfg(unix)]
#[gpui_kit::test]
fn session_roots_native_reply_never_substitutes_a_unicode_lookalike(cx: &mut TestAppContext) {
    use std::os::unix::ffi::OsStringExt as _;
    let lab = Lab::new();
    let quick = folder_picker(cx, &lab.path("api"));
    let invalid = lab.root.join(std::ffi::OsString::from_vec(vec![b'x', 0xff]));
    // APFS refuse cet octet. La réponse ne doit pas viser le répertoire
    // distinct, bien réel, dont le nom contient le caractère de remplacement.
    std::fs::create_dir(lab.root.join("x�")).unwrap();
    quick.update(cx, |q, cx| q.add_extra_folder(cx));
    cx.run_until_parked();
    cx.simulate_path_prompt_response(|_| Some(vec![lab.root.join("client"), invalid]));
    cx.run_until_parked();
    quick.update(cx, |q, _| {
        assert!(q.roots.extras.is_empty(), "la sélection doit être refusée en entier");
        assert!(q.refusal.is_some());
    });
}

fn choose_extras(cx: &mut TestAppContext, quick: &Entity<QuickStart>, mock: &MockHarness, extras: Vec<String>) {
    quick.update(cx, |q, cx| q.add_extra_folder(cx));
    cx.run_until_parked();
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && options.multiple && !options.files);
        Some(extras.into_iter().map(PathBuf::from).collect())
    });
    settle(cx, mock);
}

/// Referme le compositeur et reconstruit tout l'état du brouillon depuis sa sauvegarde.
/// Le profil et le projet choisi restent les mêmes.
fn reopen_after_quit(
    cx: &mut TestAppContext, window: AnyWindowHandle, quick: Entity<QuickStart>, mock: &MockHarness,
) -> (AnyWindowHandle, Entity<QuickStart>) {
    let slot = quick.read_with(cx, |q, _| q.slot);
    cx.update_window(window, |_, w, _| w.remove_window()).unwrap();
    drop(quick);
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| {
        assert!(d.flush(slot.key(), cx));
        d.reset(cx);
        d.load(cx);
    });
    let result = cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| cx.new(|cx| QuickStart::new(slot, w, cx))).unwrap()
    });
    settle(cx, mock);
    result
}

#[gpui_kit::test]
fn dev_ins_267_reprise_le_clavier_ne_reduit_pas_la_demande_au_projet_principal(cx: &mut TestAppContext) {
    use inser_agents::compose::storage::{StoreName, local_store};

    let lab = Lab::new();
    let (window, quick, mock) = open(cx, &lab.path("api"));
    announce_extra_directories(&mock);
    let text = "Vérifie src/index.rs dans les deux dépôts.";
    cx.update_window(window, |_, w, cx| {
        quick.update(cx, |q, cx| q.focus(w, cx));
        w.render_frame(cx);
        w.input(text, cx);
    }).unwrap();
    choose_extras(cx, &quick, &mock, vec![lab.path("client")]);
    quick.update(cx, |q, cx| assert!(!q.roots_allow_send(cx)));
    let (window, quick) = reopen_after_quit(cx, window, quick, &mock);
    let saved = cx.update(local_store).read(StoreName::Drafts).unwrap();
    assert!(!serde_json::to_string(&saved.entries).unwrap().contains(&lab.path("client")));
    quick.update(cx, |q, cx| {
        assert_eq!(q.text(cx), text);
        assert!(q.roots.extras.is_empty(), "la relecture ne réactive aucun dossier");
    });
    enter(cx, window, &quick, &mock, "");
    assert!(mock.calls_to("harness_start").is_empty(), "Entrée a démarré le brouillon sur un seul dépôt");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("quick-start-roots-allow-direct").is_none());
        assert!(w.try_find("quick-start-roots-drafts").is_none());
        w.click("quick-start-send", cx);
    }).unwrap();
    settle(cx, &mock);
    assert!(mock.calls_to("harness_start").is_empty());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("quick-start-roots-keep-primary", cx);
    }).unwrap();
    settle(cx, &mock);
    let (window, quick) = reopen_after_quit(cx, window, quick, &mock);
    quick.update(cx, |q, cx| assert_eq!(q.text(cx), text));
    enter(cx, window, &quick, &mock, "");
    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["repo"], lab.path("api"));
    assert!(starts[0].get("extraDirectories").is_none());
}

#[gpui_kit::test]
fn dev_ins_267_reprise_apres_saisie_bloque_la_comparaison_sauf_apres_effacement(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let (window, quick, mock) = open_with(cx, &lab.path("api"), true);
    choose_extras(cx, &quick, &mock, vec![lab.path("client")]);
    enter(cx, window, &quick, &mock, "Vérifie ces deux dépôts");
    let (window, quick) = reopen_after_quit(cx, window, quick, &mock);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("quick-start-compare").is_none(), "la comparaison perdrait les autres dépôts");
        quick.update(cx, |q, cx| q.focus(w, cx));
        w.press("cmd-a", cx);
        w.press("backspace", cx);
    }).unwrap();
    settle(cx, &mock);
    quick.update(cx, |q, cx| assert_eq!(q.text(cx), ""));
    let (window, quick) = reopen_after_quit(cx, window, quick, &mock);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("quick-start-compare").is_some());
        assert!(w.try_find("quick-start-roots").is_none());
    }).unwrap();
    quick.update(cx, |q, cx| assert!(q.roots_allow_send(cx)));
    assert!(mock.calls_to("harness_start").is_empty());
}

#[gpui_kit::test]
fn dev_ins_267_reselection_annulable_puis_brouillons_separes_sans_envoi(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let (window, quick, mock) = open(cx, &lab.path("api"));
    let store = cx.update(AgentsStore::global);
    store.update(cx, |s, cx| assert!(s.open_draft(DraftSlot::Second, Some(lab.path("api")), cx)));
    choose_extras(cx, &quick, &mock, vec![lab.path("client")]);
    enter(cx, window, &quick, &mock, "Comparer les fichiers");
    let (window, quick) = reopen_after_quit(cx, window, quick, &mock);
    for selected in [None, Some(vec![lab.root.join("client")])] {
        cx.update_window(window, |_, w, cx| {
            with_language(Language::French, || {
                w.refresh();
                w.render_frame(cx);
                assert!(label(w, "quick-start-roots-review").contains("plusieurs dossiers"));
                assert_eq!(label(w, "quick-start-roots-keep-primary"), "Garder seulement le projet principal");
                w.click("quick-start-roots-reselect", cx);
            });
        }).unwrap();
        cx.run_until_parked();
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| selected);
        settle(cx, &mock);
        quick.update(cx, |q, cx| assert!(!q.roots_allow_send(cx)));
    }
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find(("quick-start-root-remove", 1usize)).label().unwrap(), "Remove");
        w.click("quick-start-roots-drafts", cx);
    }).unwrap();
    settle(cx, &mock);
    quick.update(cx, |q, cx| {
        assert!(q.roots_allow_send(cx));
        assert_eq!(q.text(cx), "Comparer les fichiers");
        let s = q.store.read(cx);
        let new_slot = s.draft_slot(1).unwrap();
        assert_eq!(s.draft_project(new_slot), Some(&lab.path("client")));
        assert!(q.drafts.read(cx).draft(new_slot.key()).text.is_empty());
    });
    let (_, quick) = reopen_after_quit(cx, window, quick, &mock);
    quick.update(cx, |q, cx| assert!(q.roots_allow_send(cx)));
    assert!(mock.calls_to("harness_start").is_empty());
}

#[gpui_kit::test]
fn dev_ins_267_nouvel_hote_aucune_relecture_des_anciens_dossiers(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let (window, quick, mock) = open(cx, &lab.path("api"));
    let client = lab.path("client");
    choose_extras(cx, &quick, &mock, vec![client.clone()]);
    enter(cx, window, &quick, &mock, "Lire les deux projets");
    let reads = || mock.calls_to("harness_folder_kind").iter().filter(|v| v["folder"] == client).count();
    let before = reads();
    assert!(before > 0);
    let store = cx.update(AgentsStore::global);
    store.update(cx, |s, cx| {
        s.bash = true;
        s.epoch += 1;
        cx.notify();
    });
    settle(cx, &mock);
    assert_eq!(reads(), before);
    quick.update(cx, |q, cx| {
        assert!(q.roots.extras.is_empty());
        assert!(matches!(q.roots_view(cx), roots::RootsView::Review));
    });
    assert!(mock.calls_to("harness_start").is_empty());
}

#[gpui_kit::test]
fn dev_ins_267_les_dossiers_homonymes_et_le_retrait_sont_distincts(cx: &mut TestAppContext) {
    let lab = Lab::new();
    for path in ["bleu/api", "vert/api"] {
        std::fs::create_dir_all(lab.root.join(path).join(".git")).unwrap();
    }
    let (window, quick, mock) = open(cx, &lab.path("client"));
    choose_extras(cx, &quick, &mock, vec![lab.path("bleu/api"), lab.path("vert/api")]);
    cx.update_window(window, |_, w, cx| {
        for language in [Language::French, Language::English] {
            with_language(language, || {
                w.refresh();
                w.render_frame(cx);
                for (i, name) in [(1usize, "bleu/api"), (2, "vert/api")] {
                    let row = w.find(("quick-start-root", i)).label().unwrap().to_string();
                    let remove = w.find(("quick-start-root-remove", i)).label().unwrap().to_string();
                    assert!(row.contains(name) && remove.contains(name), "{row} · {remove}");
                    assert!(!row.contains(&lab.path(name)) && !remove.contains(&lab.path(name)));
                }
            });
        }
        w.click(("quick-start-root-remove", 1usize), cx);
    }).unwrap();
    settle(cx, &mock);
    quick.update(cx, |q, _| assert_eq!(q.roots.extras, [lab.path("vert/api")]));
    assert!(mock.calls_to("harness_start").is_empty());
}

#[cfg(feature = "automation")]
#[gpui_kit::test]
fn session_roots_d34_meme_refus_avec_le_selecteur_et_la_commande_de_recette(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let (window, quick, mock) = open(cx, &lab.path("api"));
    announce_extra_directories(&mock);
    let panel = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("quick-start-roots-keep-primary").is_some());
            assert!(w.try_find("quick-start-roots-allow-direct").is_none());
            let rows = [0usize, 1].map(|i| w.find(("quick-start-root", i)).label().unwrap().to_string());
            let refusal = label(w, "quick-start-roots-refusal");
            assert!(refusal.contains("doesn’t identify each folder"), "{refusal}");
            (rows, refusal)
        }).unwrap()
    };
    choose_extras(cx, &quick, &mock, vec![lab.path("client")]);
    let manual = panel(cx);
    cx.update_window(window, |_, w, cx| {
        w.click("quick-start-roots-keep-primary", cx);
        quick.update(cx, |q, cx| q.focus(w, cx));
        w.render_frame(cx);
        QuickStart::pick_test_folder(lab.root.join("autre-profil"), w, cx).unwrap();
    }).unwrap();
    settle(cx, &mock);
    quick.update(cx, |q, _| assert!(q.roots.extras.is_empty(), "autre projet actif"));
    cx.update_window(window, |_, w, cx| {
        QuickStart::pick_test_folder(lab.root.clone(), w, cx).unwrap();
        QuickStart::pick_test_folder(lab.root.clone(), w, cx).unwrap();
    }).unwrap();
    settle(cx, &mock);
    assert!(!cx.did_prompt_for_paths());
    quick.update(cx, |q, _| assert_eq!(q.roots.extras, [lab.path("client")]));
    assert_eq!(panel(cx), manual);
    enter(cx, window, &quick, &mock, "Modifie src/index.rs");
    assert!(mock.calls_to("harness_start").is_empty());
}

/// Tape `text` puis Entrée dans l'écran.
fn enter(cx: &mut TestAppContext, window: AnyWindowHandle, quick: &Entity<QuickStart>, mock: &MockHarness, text: &str) {
    cx.update_window(window, |_, w, cx| {
        quick.update(cx, |q, cx| q.focus(w, cx));
        w.render_frame(cx);
        w.input(text, cx);
        w.press("enter", cx);
    })
    .unwrap();
    settle(cx, mock);
}

fn announce_extra_directories(mock: &MockHarness) {
    let f: Override = Arc::new(|params, m| {
        let real = m.real_call("harness_status", params);
        Box::pin(async move {
            let mut status = real.await?;
            status["rpcProtocol"] = json!(4);
            status["extraDirectoriesProtocol"] = json!(1);
            Ok(status)
        })
    });
    mock.set_override("harness_status", Some(f));
}

#[gpui_kit::test]
fn session_roots_drafts_open_empty_beside_original_without_starting(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let (window, quick, mock) = open(cx, &lab.path("api"));
    announce_extra_directories(&mock);
    let store = cx.update(AgentsStore::global);
    store.update(cx, |s, cx| assert!(s.open_draft(DraftSlot::Second, Some(lab.path("api")), cx)));
    settle(cx, &mock);
    cx.update_window(window, |_, w, cx| {
        quick.update(cx, |q, cx| {
            q.pick_mode(PermissionMode::Plan);
            q.focus(w, cx);
        });
        w.render_frame(cx);
        w.input("Uniquement pour l’API", cx);
    }).unwrap();
    choose_extras(cx, &quick, &mock, vec![lab.path("client"), lab.path("client")]);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(label(w, "quick-start-roots-drafts"), "Open a draft per repository");
        w.click("quick-start-roots-drafts", cx);
    }).unwrap();
    settle(cx, &mock);
    quick.update(cx, |q, cx| {
        assert!(q.roots.extras.is_empty());
        assert_eq!(q.text(cx), "Uniquement pour l’API");
        assert_eq!(q.mode, Some(PermissionMode::Plan));
        let drafts = DraftsStore::global(cx);
        let s = q.store.read(cx);
        assert_eq!(s.pane_count(), 2);
        assert_eq!(s.draft_slot(s.active_pane()), Some(DraftSlot::Second));
        assert_eq!(s.draft_project(DraftSlot::Second), Some(&lab.path("api")));
        let other = s.draft_slot(1).unwrap();
        assert_ne!(other, DraftSlot::Second);
        assert_eq!(s.draft_project(other), Some(&lab.path("client")));
        assert!(drafts.read(cx).draft(other.key()).text.is_empty());
    });
    assert!(mock.calls_to("harness_start").is_empty());
    assert!(mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn session_roots_drafts_ignore_a_reply_for_the_previous_connection(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let (window, quick, mock) = open(cx, &lab.path("api"));
    let store = cx.update(AgentsStore::global);
    store.update(cx, |s, cx| assert!(s.open_draft(DraftSlot::Second, Some(lab.path("api")), cx)));
    choose_extras(cx, &quick, &mock, vec![lab.path("client")]);
    let before = store.read_with(cx, |s, _| s.screen());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("quick-start-roots-drafts", cx);
        store.update(cx, |s, cx| {
            s.epoch += 1;
            cx.notify();
        });
    }).unwrap();
    settle(cx, &mock);
    assert_eq!(store.read_with(cx, |s, _| s.screen()), before);
    quick.update(cx, |q, _| assert_eq!(q.roots.extras, [lab.path("client")]));
    assert!(mock.calls_to("harness_start").is_empty());
}

#[gpui_kit::test]
fn session_roots_drafts_offer_retry_without_loss_when_all_slots_are_busy(cx: &mut TestAppContext) {
    use inser_agents::compose::drafts::Draft;
    let lab = Lab::new();
    let (window, quick, mock) = open(cx, &lab.path("api"));
    let store = cx.update(AgentsStore::global);
    store.update(cx, |s, cx| assert!(s.open_draft(DraftSlot::Second, Some(lab.path("api")), cx)));
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| {
        for slot in [DraftSlot::Primary, DraftSlot::Third, DraftSlot::Fourth] {
            d.set_draft(slot.key(), Draft::text(slot.key()), cx);
        }
    });
    choose_extras(cx, &quick, &mock, vec![lab.path("client")]);
    let before = store.read_with(cx, |s, _| s.screen());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("quick-start-roots-drafts", cx);
    }).unwrap();
    settle(cx, &mock);
    assert_eq!(store.read_with(cx, |s, _| s.screen()), before);
    drafts.update(cx, |d, cx| {
        for slot in [DraftSlot::Primary, DraftSlot::Third, DraftSlot::Fourth] {
            assert_eq!(d.draft(slot.key()).text, slot.key());
        }
        d.set_draft(DraftSlot::Third.key(), Draft::default(), cx);
    });
    settle(cx, &mock);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(label(w, "quick-start-roots-drafts-error").contains("Not enough free panes"));
        w.click("quick-start-roots-drafts", cx);
    }).unwrap();
    settle(cx, &mock);
    store.read_with(cx, |s, _| {
        assert_eq!(s.pane_count(), 2);
        assert_eq!(s.draft_slot(1), Some(DraftSlot::Third));
        assert_eq!(s.draft_project(DraftSlot::Third), Some(&lab.path("client")));
    });
    assert!(mock.calls_to("harness_start").is_empty());
}

#[gpui_kit::test]
fn session_roots_drafts_recheck_object_before_opening(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let (window, quick, mock) = open(cx, &lab.path("api"));
    let store = cx.update(AgentsStore::global);
    store.update(cx, |s, cx| assert!(s.open_draft(DraftSlot::Second, Some(lab.path("api")), cx)));
    choose_extras(cx, &quick, &mock, vec![lab.path("client")]);
    let before = store.read_with(cx, |s, _| s.screen());
    std::fs::rename(lab.root.join("client"), lab.root.join("ancien")).unwrap();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("quick-start-roots-drafts", cx);
    }).unwrap();
    settle(cx, &mock);
    assert_eq!(store.read_with(cx, |s, _| s.screen()), before);
    quick.update(cx, |q, _| assert_eq!(q.roots.extras, vec![lab.path("client")]));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("quick-start-roots-drafts").is_none());
        assert!(w.try_find("quick-start-roots-keep-primary").is_some());
    }).unwrap();
    assert!(mock.calls_to("harness_start").is_empty());
}

#[gpui_kit::test]
fn session_roots_quick_start_refuse_le_multi_depot_puis_repart_en_mono(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let (window, quick, mock) = open(cx, &lab.path("api"));
    choose_extras(cx, &quick, &mock, vec![lab.path("client")]);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let panel = label(w, "quick-start-roots");
        assert!(!panel.is_empty());
        let refusal = label(w, "quick-start-roots-refusal");
        assert!(refusal.contains("doesn’t announce additional folders"), "{refusal}");
        assert!(w.try_find("quick-start-roots-keep-primary").is_some());
    })
    .unwrap();
    enter(cx, window, &quick, &mock, "Aligne le client sur l'API.");
    assert!(mock.calls_to("harness_start").is_empty(), "aucun départ sans négociation");

    // L'hôte annonce `extraDirectoriesProtocol` 1, mais ne qualifie pas ses résultats par racine.
    announce_extra_directories(&mock);
    quick.update(cx, |q, cx| {
        q.roots = Default::default();
        q.roots.extras = vec![lab.path("client")];
        q.read_roots(cx);
    });
    settle(cx, &mock);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let refusal = label(w, "quick-start-roots-refusal");
        assert!(refusal.contains("doesn’t identify each folder"), "{refusal}");
        assert!(w.try_find("quick-start-roots-allow-direct").is_none(), "aucun accord proposé avant la preuve");
    })
    .unwrap();
    // L'accès réel de chaque racine, en français.
    cx.update_window(window, |_, w, cx| {
        with_language(Language::French, || {
            w.refresh();
            w.render_frame(cx);
            let refusal = label(w, "quick-start-roots-refusal");
            assert!(refusal.contains("n’identifie pas chaque dossier"), "{refusal}");
        })
    })
    .unwrap();
    quick.update(cx, |q, cx| match q.roots_view(cx) {
        roots::RootsView::Ready { plan, .. } => {
            assert_eq!(plan.lines.len(), 2);
            assert!(plan.lines[1].access_text().contains("Direct access"), "{}", plan.lines[1].access_text());
        }
        _ => panic!("racines lues attendues"),
    });
    enter(cx, window, &quick, &mock, "");
    assert!(mock.calls_to("harness_start").is_empty(), "aucun départ sans attribution prouvée");

    // Retirer le dossier au clavier : la session redevient mono-dépôt et part comme avant.
    cx.update_window(window, |_, w, cx| {
        quick.update(cx, |q, cx| q.focus(w, cx));
        w.press("ctrl-shift-backspace", cx);
    })
    .unwrap();
    settle(cx, &mock);
    quick.update(cx, |q, _| assert!(q.roots.extras.is_empty()));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("quick-start-roots").is_none(), "mono-dépôt : aucun panneau");
    })
    .unwrap();
    enter(cx, window, &quick, &mock, "");
    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1, "le brouillon part une fois");
    assert!(starts[0].get("extraDirectories").is_none());
    assert_eq!(starts[0]["repo"], json!(lab.path("api")));
}

#[gpui_kit::test]
fn session_roots_quick_start_doublon_elimine_part_en_mono(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let (window, quick, mock) = open(cx, &lab.path("api"));
    choose_extras(cx, &quick, &mock, vec![format!("{}/", lab.path("api"))]);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let mono = label(w, "quick-start-roots-mono");
        assert!(mono.contains("Only the primary project remains"), "{mono}");
    })
    .unwrap();
    enter(cx, window, &quick, &mock, "Corrige la version.");
    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1);
    assert!(starts[0].get("extraDirectories").is_none(), "le doublon n'est jamais envoyé");
}

/// La comparaison (US30) démarre ses sessions sur le seul projet principal : avec des dossiers
/// supplémentaires choisis, elle les perdrait sans le dire. Elle n'est donc pas proposée, un volet
/// déjà ouvert se ferme, et rien ne démarre ; retirer les dossiers la rend telle quelle.
#[gpui_kit::test]
fn session_roots_quick_start_comparaison_retiree_tant_que_des_dossiers_sont_choisis(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let (window, quick, mock) = open_with(cx, &lab.path("api"), true);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("quick-start-compare").is_some(), "mono-dépôt : la comparaison reste proposée");
        w.click("quick-start-compare", cx);
        w.render_frame(cx);
        assert!(w.try_find("comparison-sheet").is_some(), "volet de comparaison ouvert");
    })
    .unwrap();
    choose_extras(cx, &quick, &mock, vec![lab.path("client")]);
    cx.update_window(window, |_, w, cx| {
        w.refresh();
        w.render_frame(cx);
        assert!(w.try_find("quick-start-roots").is_some(), "les racines sont montrées");
        assert!(w.try_find("quick-start-compare").is_none(), "aucune comparaison avec des dossiers supplémentaires");
        assert!(w.try_find("comparison-sheet").is_none(), "le volet ouvert se ferme");
    })
    .unwrap();
    quick.update(cx, |q, _| assert!(q.comparison.is_none(), "aucun volet gardé en mémoire"));
    assert!(mock.calls_to("harness_start").is_empty(), "rien ne démarre");

    // Retirer le dossier : la comparaison revient, sans départ.
    quick.update(cx, |q, cx| q.keep_primary_only(cx));
    settle(cx, &mock);
    cx.update_window(window, |_, w, cx| {
        w.refresh();
        w.render_frame(cx);
        assert!(w.try_find("quick-start-roots").is_none());
        assert!(w.try_find("quick-start-compare").is_some(), "mono-dépôt retrouvé : comparaison proposée");
    })
    .unwrap();
    assert!(mock.calls_to("harness_start").is_empty());
}

// ---------- départ avec droits par dossier (`rootAttributionProtocol` 1) ----------

fn announce_rights_by_folder(mock: &MockHarness) {
    let status: Override = Arc::new(|params, m| {
        let real = m.real_call("harness_status", params);
        Box::pin(async move {
            let mut status = real.await?;
            status["rpcProtocol"] = json!(4);
            status["extraDirectoriesProtocol"] = json!(1);
            status["rootAttributionProtocol"] = json!(1);
            Ok(status)
        })
    });
    mock.set_override("harness_status", Some(status));
    let start: Override = Arc::new(|params, m| {
        let mut plain = params.clone();
        let fields = plain.as_object_mut().unwrap();
        let extra = fields.remove("extraDirectories");
        fields.remove("rootAttribution");
        let real = m.real_call("harness_start", plain);
        Box::pin(async move {
            let mut view = real.await?;
            let mut roots = vec![json!({"rootId": "primary", "path": view["repo"], "primary": true, "state": "present"})];
            for path in extra.iter().flat_map(|e| e.as_array().unwrap()) {
                roots.push(json!({"rootId": format!("x-{path}"), "path": path, "primary": false, "state": "present"}));
            }
            view["roots"] = json!(roots);
            Ok(view)
        })
    });
    mock.set_override("harness_start", Some(start));
}

/// L'écran et le store lisent la même annonce, comme après une vraie connexion.
fn open_rooted(cx: &mut TestAppContext, lab: &Lab) -> (AnyWindowHandle, Entity<QuickStart>, MockHarness) {
    let (window, quick, mock) = open(cx, &lab.path("api"));
    announce_rights_by_folder(&mock);
    cx.update(AgentsStore::global).update(cx, |s, _| s.rooted_starts = true);
    choose_extras(cx, &quick, &mock, vec![lab.path("client")]);
    (window, quick, mock)
}

#[gpui_kit::test]
fn dev_ins_96_le_depart_emporte_les_dossiers_confirmes_et_leurs_droits(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let (window, quick, mock) = open_rooted(cx, &lab);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let refusal = label(w, "quick-start-roots-refusal");
        assert!(refusal.contains("a file you approve is written there directly"), "{refusal}");
    }).unwrap();
    enter(cx, window, &quick, &mock, "Aligne le client sur l’API.");
    assert!(mock.calls_to("harness_start").is_empty(), "aucun départ avant l’accord sur la liste exacte");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("quick-start-roots-allow-direct", cx);
        w.render_frame(cx);
        assert!(label(w, "quick-start-roots-ready").contains("asks you first"));
        assert!(label(w, "quick-start-roots").contains("folders"));
        let extra = w.find(("quick-start-root", 1usize)).label().unwrap_or_default().to_string();
        assert!(extra.contains("each write asks you first"), "{extra}");
    }).unwrap();
    enter(cx, window, &quick, &mock, "");
    let starts = mock.calls_to("harness_start");
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["repo"], lab.path("api"));
    assert_eq!(starts[0]["extraDirectories"], json!([lab.path("client")]));
    assert_eq!(starts[0]["rootAttribution"], 1);
    assert!(starts[0].get("workers").is_none(), "les travailleurs n’ont aucun droit sur ces dossiers");
    let store = cx.update(AgentsStore::global);
    let id = starts[0]["taskId"].as_str().unwrap().to_owned();
    store.update(cx, |s, _| assert!(s.is_rooted(&id)));
}

/// Un autre dossier prend le chemin entre l'accord et l'envoi : rien ne part.
#[gpui_kit::test]
fn dev_ins_96_un_dossier_remplace_apres_l_accord_arrete_le_depart(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let (window, quick, mock) = open_rooted(cx, &lab);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("quick-start-roots-allow-direct", cx);
    }).unwrap();
    std::fs::rename(lab.path("client"), lab.path("ancien")).unwrap();
    std::fs::create_dir_all(lab.path("client/.git")).unwrap();
    enter(cx, window, &quick, &mock, "Aligne le client sur l’API.");
    settle(cx, &mock);
    assert!(mock.calls_to("harness_start").is_empty());
    let text = quick.update(cx, |q, cx| q.text(cx));
    assert_eq!(text, "Aligne le client sur l’API.", "le texte reste à l’utilisateur");
}

/// Un hôte qui retire l'annonce après l'affichage ne reçoit jamais de dossiers sans droits.
#[gpui_kit::test]
fn dev_ins_96_sans_annonce_au_moment_du_depart_rien_ne_part(cx: &mut TestAppContext) {
    let lab = Lab::new();
    let (window, quick, mock) = open_rooted(cx, &lab);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("quick-start-roots-allow-direct", cx);
    }).unwrap();
    let store = cx.update(AgentsStore::global);
    let slot = quick.read_with(cx, |q, _| q.slot);
    let pane = store.update(cx, |s, cx| {
        assert!(s.open_draft(slot, Some(lab.path("api")), cx));
        s.rooted_starts = false;
        s.draft_index(slot)
    });
    assert!(pane.is_some());
    enter(cx, window, &quick, &mock, "Aligne le client sur l’API.");
    assert!(mock.calls_to("harness_start").is_empty());
    // Le refus rend le texte au même brouillon, sans ouvrir une session que l'hôte ne connaît pas.
    settle(cx, &mock);
    assert_eq!(quick.update(cx, |q, cx| q.text(cx)), "Aligne le client sur l’API.");
    store.update(cx, |s, _| assert_eq!(s.draft_index(slot), pane));
}

/// DEV-INS-312 : la préférence Yolo reste écrite sous une règle qui s'arrête à Auto ; la session part
/// en Auto et l'écran le dit. Une règle illisible n'en laisse partir aucune.
#[gpui_kit::test]
fn une_preference_au_dessus_de_la_regle_part_dans_le_mode_permis(cx: &mut TestAppContext) {
    use inser_agents::harness::{PolicyMode, PolicyRules};
    let (window, quick, mock) = open(cx, "C:/Projets/inser");
    let rules = |mode| PolicyRules { max_mode: mode, engines: Some(vec!["claude".into()]), ..Default::default() };
    let impose = |rules: PolicyRules, cx: &mut TestAppContext| {
        cx.update(|cx| AgentsStore::global(cx).update(cx, |s, cx| {
            s.impose_policy(Some("Exemple"), rules);
            cx.notify();
        }));
        cx.run_until_parked();
    };
    quick.update(cx, |q, _| q.pick_mode(PermissionMode::Full));
    impose(rules(Some(PolicyMode::Auto)), cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(label(w, "quick-start-mode"), "Auto");
        assert_eq!(label(w, "quick-start-mode-notice"), "Exemple does not allow Yolo mode.");
        quick.update(cx, |q, cx| {
            let mode = q.resolution(&q.choice(cx), cx);
            assert_eq!((mode.mode, q.mode), (Some(PermissionMode::Auto), Some(PermissionMode::Full)));
        });
    }).unwrap();
    // Le moteur choisi n'est plus permis : rien ne part.
    impose(PolicyRules { engines: Some(vec!["codex".into()]), ..Default::default() }, cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(label(w, "quick-start-mode-notice"), "Exemple does not allow Claude Code.");
        quick.update(cx, |q, cx| assert!(q.resolution(&q.choice(cx), cx).mode.is_none()));
    }).unwrap();
    assert!(mock.calls_to("harness_start").is_empty());
}
