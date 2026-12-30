use std::sync::Arc;

use gpui_kit::{AnyWindowHandle, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_agents::compose::drafts::{Draft, DraftsStore};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{EventSink, HarnessClient, HarnessFuture, HarnessTransport, JournalEvent, Subscription, TaskState, mock::{MockHarness, MockOptions}, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::{HarnessLink, Layout, View, past_tasks};
use inser_core::i18n::{Language, with_language};
use serde_json::json;

use super::super::*;

const FIRST: &str = "desk-1795940000000-aaaaaa";
const SECOND: &str = "desk-1795940000001-bbbbbb";
const A: &str = "/test/api";
const B: &str = "/test/client.worktrees/verger";

/// Un harness qui ne répond jamais. Le vrai transport répondait depuis son propre fil : l'essai
/// échouait quand la réponse arrivait avant sa fin.
struct Silent;

impl HarnessTransport for Silent {
    fn call(&self, _: &str, _: serde_json::Value) -> HarnessFuture<serde_json::Value> {
        Box::pin(futures::future::pending())
    }
    fn subscribe(&self, _: EventSink) -> HarnessFuture<Subscription> {
        Box::pin(futures::future::pending())
    }
    fn is_real(&self) -> bool {
        true
    }
}

/// Une fenêtre déjà sur Changements. Le harness se tait : une relecture implicite ferait
/// perdre l'état Ready et échouerait le contrôle des deux instantanés.
struct Cached {
    window: AnyWindowHandle,
    panel: Entity<ContextPanel>,
    store: Entity<AgentsStore>,
}

impl Cached {
    fn new(cx: &mut TestAppContext, bash: bool) -> Self {
        use inser_agents::store::ChangesSlot;

        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(Silent)));
            inser_agents_ui::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.connected = true;
                s.view = View::Sessions;
                s.context_open = true;
                s.panes = vec![FIRST.into(), SECOND.into()];
                s.layout = Layout::Cols;
                s.bash = bash;
                s.rpc_protocol = Some(4);
                for (id, repo, title, count) in [(FIRST, A, "Pomme", 1), (SECOND, B, "Cerise", 2)] {
                    let task = past_tasks(&[JournalEvent {
                        seq: 1, ts_ms: 1, task_id: id.into(), turn: None, kind: "task.created".into(),
                        payload: json!({"repo":repo, "engine":"codex"}).as_object().unwrap().clone(),
                    }]).pop().unwrap();
                    s.tasks.insert(id.into(), task);
                    s.catalog.entry(id.into()).or_default().title = Some(title.into());
                    let data = serde_json::from_value(json!({
                        "state":"ready", "repo":repo, "base":"", "truncated":false,
                        "files":[{"path":"src/index.rs","status":"M","binary":false,"add":count,"del":0}]
                    })).unwrap();
                    s.changes.insert(id.into(), ChangesSlot::Ready { data });
                }
                s
            });
            AgentsStore::set_global(cx, store.clone());
            DraftsStore::global(cx).update(cx, |drafts, cx| {
                drafts.set_draft(FIRST, Draft::text("Texte A"), cx);
                drafts.set_draft(SECOND, Draft::text("Texte B"), cx);
            });
            ReviewTabs::global(cx).update(cx, |tabs, _| {
                tabs.sets.insert(FIRST.into(), TabSet { open: vec![ReviewTab::Changes], active: 0 });
                tabs.sets.insert(SECOND.into(), TabSet { open: vec![ReviewTab::Files], active: 0 });
            });
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(256.), px(400.)) })),
                ..Default::default()
            };
            let (window, panel) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| {
                let mut p = ContextPanel::new(w, cx);
                p.shown = Some((FIRST.into(), "changes".into()));
                p
            })).unwrap();
            Self { window, panel, store }
        })
    }

    fn frame(&self, cx: &mut TestAppContext, act: impl FnOnce(&mut Window, &mut App)) {
        cx.run_until_parked();
        cx.update_window(self.window, |_, w, cx| {
            w.render_frame(cx);
            w.render_frame(cx);
            act(w, cx);
        }).unwrap();
    }

    fn all(&self, cx: &mut TestAppContext) {
        self.frame(cx, |w, cx| w.click("diff-session", cx));
        self.frame(cx, |w, cx| {
            let entry = w.try_find("menu-top-3").expect("le menu des deux volets doit proposer leur récapitulatif");
            assert_eq!(entry.label(), Some(tr("All panes", "Tous les volets")));
            w.press("end", cx);
            w.press("enter", cx);
        });
    }

    fn interrupted_click(w: &mut Window, target: &str, cx: &mut App, change: impl FnOnce(&mut App)) {
        use gpui_kit::{InputEvent as _, MouseUpEvent};
        w.hover(target.to_owned(), cx);
        let position = w.find(target.to_owned()).bounds().center();
        let button = MouseButton::Left;
        let modifiers = Modifiers::default();
        w.dispatch_event(MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }.to_platform_input(), cx);
        w.render_frame(cx);
        change(cx);
        w.render_frame(cx);
        w.dispatch_event(MouseUpEvent { button, position, modifiers, click_count: 1 }.to_platform_input(), cx);
    }
}

#[gpui_kit::test]
fn dev_ins_242_homonymes_en_veille_sans_chargement(cx: &mut TestAppContext) {
    let b = Cached::new(cx, false);
    b.all(cx);
    b.frame(cx, |w, cx| {
        assert_eq!(w.find("diff-session").label(), Some("Changes in all panes"));
        assert!(w.find("diff-all-panes").label().unwrap().contains("include whitespace"));
        for (row, pane, count) in [("diff-all-file-0-0", "1 · api · Pomme", "+1"), ("diff-all-file-1-0", "2 · client · verger · Cerise", "+2")] {
            let row = w.find(row);
            let label = row.label().unwrap();
            assert!(label.contains(pane) && label.contains("src/index.rs") && label.contains("Session") && label.contains(count), "{label}");
            assert!(row.bounds().right() <= px(256.));
        }
        assert!(w.try_find("diff-scope").is_none());
        assert!(w.try_find("diff-more").is_none());
        let store = b.store.read(cx);
        assert_eq!(store.active_pane(), 0);
        assert!(store.changes.values().all(|slot| matches!(slot, inser_agents::store::ChangesSlot::Ready { .. })));
        assert!(store.changes_focus.is_none());
        assert!(!b.panel.read(cx).changes.contains_key(SECOND));
        w.press("escape", cx);
    });
    b.frame(cx, |w, cx| {
        assert!(w.try_find("diff-scope").is_some());
        assert!(b.panel.read(cx).change_panes.focus.is_focused(w));
    });
}

#[gpui_kit::test]
fn dev_ins_242_bash_charge_ou_absent_jamais_confondus(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let b = Cached::new(cx, true);
        b.store.update(cx, |s, cx| {
            s.changes.remove(SECOND);
            cx.notify();
        });
        b.all(cx);
        b.frame(cx, |w, cx| {
            assert_eq!(w.find("diff-session").label(), Some("Changements de tous les volets"));
            assert!(w.find("diff-all-pane-1").label().unwrap().contains("Non chargé"));
            assert!(w.try_find("diff-all-file-1-0").is_none());
            assert!(!b.store.read(cx).changes.contains_key(SECOND));
            assert!(!b.panel.read(cx).changes.contains_key(SECOND));
            Cached::interrupted_click(w, "diff-all-file-0-0", cx, |cx| b.store.update(cx, |s, cx| {
                s.epoch += 1;
                cx.notify();
            }));
            assert!(b.store.read(cx).changes_focus.is_none());
        });
        b.frame(cx, |w, _| assert!(w.try_find("diff-all-panes").is_none()));
    });
}

#[gpui_kit::test]
fn dev_ins_242_changement_entre_appui_et_relachement(cx: &mut TestAppContext) {
    use inser_agents::store::ChangesSlot;
    let b = Cached::new(cx, true);
    b.frame(cx, |w, cx| w.click("diff-session", cx));
    b.frame(cx, |w, cx| w.click("menu-top-3", cx));
    b.frame(cx, |w, cx| {
        Cached::interrupted_click(w, "diff-all-file-1-0", cx, |cx| b.store.update(cx, |s, cx| {
            let mut data = s.changes[SECOND].data().unwrap().clone();
            data.files[0].path = "src/changement.rs".into();
            s.changes.insert(SECOND.into(), ChangesSlot::Ready { data });
            cx.notify();
        }));
        assert_eq!(b.store.read(cx).active_pane(), 0);
        assert!(b.store.read(cx).changes_focus.is_none());
    });
    b.frame(cx, |w, cx| {
        assert!(w.find("diff-all-file-1-0").label().unwrap().contains("src/changement.rs"));
        w.click("diff-all-file-1-0", cx);
    });
    b.frame(cx, |w, cx| {
        assert_eq!(b.store.read(cx).active_pane(), 1);
        assert!(w.find("diff-file:src/changement.rs").visible());
        assert!(b.store.read(cx).changes.values().all(|slot| matches!(slot, ChangesSlot::Ready { .. })));
    });
}

#[gpui_kit::test]
fn dev_ins_242_liste_longue_tests_masques_et_nouveau_choix_du_fil(cx: &mut TestAppContext) {
    use inser_agents::review::diff_view::DiffView;
    use inser_agents::store::ChangesSlot;
    let b = Cached::new(cx, false);
    b.store.update(cx, |s, cx| {
        let mut data = s.changes[SECOND].data().unwrap().clone();
        let mut file = data.files[0].clone();
        data.files.clear();
        for i in 0..250 {
            file.path = format!("src/branche/{i}.rs");
            data.files.push(file.clone());
        }
        file.path = "tests/équipe/".into();
        data.files.push(file);
        s.changes.insert(SECOND.into(), ChangesSlot::Ready { data });
        let mut data = s.changes[FIRST].data().unwrap().clone();
        data.files[0].path = "tests/masquée.rs".into();
        data.truncated = true;
        s.changes.insert(FIRST.into(), ChangesSlot::Ready { data });
        DiffView::global(cx).update(cx, |view, cx| view.change(|p| p.hide_tests = true, cx));
        cx.notify();
    });
    b.all(cx);
    b.frame(cx, |w, cx| {
        assert!(w.find("diff-all-pane-0").label().unwrap().contains("Partial · Tests hidden"));
        assert!(w.try_find("diff-all-file-0-0").is_none());
        assert!(w.try_find("diff-all-file-1-250").is_none());
        w.press("end", cx);
    });
    b.frame(cx, |w, cx| {
        let repo = w.find("diff-all-file-1-250");
        let name = repo.label().unwrap();
        assert!(repo.visible() && name.contains("tests/équipe") && name.contains("Git repository"), "{name}");
        assert!(!name.contains("+2"));
        b.store.update(cx, |s, cx| s.show_changes(FIRST, Some("tests/masquée.rs".into()), cx));
    });
    b.frame(cx, |w, cx| {
        assert!(w.try_find("diff-all-panes").is_none());
        assert!(w.find("diff-file:tests/masquée.rs").visible());
        assert_eq!(b.store.read(cx).active_pane(), 0);
    });
}

#[gpui_kit::test]
fn dev_ins_242_erreur_et_relecture_sans_repli_sur_les_anciens_fichiers(cx: &mut TestAppContext) {
    use inser_agents::review::files::compare::{DiffCompare, DiffScope, ScopeState, TaskDiff};
    use inser_agents::store::ChangesSlot;
    let b = Cached::new(cx, true);
    b.store.update(cx, |s, cx| {
        let data = s.changes[FIRST].data().cloned();
        s.changes.insert(FIRST.into(), ChangesSlot::Loading { data });
        DiffCompare::global(cx).update(cx, |d, cx| {
            let state = ScopeState::Error { error: "Private host error".into(), previous: None };
            d.tasks.insert(SECOND.into(), TaskDiff { scope: DiffScope::Turn(9), state });
            cx.notify();
        });
        cx.notify();
    });
    b.all(cx);
    b.frame(cx, |w, cx| {
        assert!(w.find("diff-all-pane-0").label().unwrap().contains("Loading"));
        let failed = w.find("diff-all-pane-1");
        let label = failed.label().unwrap();
        assert!(label.contains("Unavailable") && label.contains("Turn 9") && !label.contains("Private host error"));
        assert!(w.try_find("diff-all-file-0-0").is_none() && w.try_find("diff-all-file-1-0").is_none());
        assert_eq!(b.store.read(cx).active_pane(), 0);
    });
}

#[gpui_kit::test]
fn dev_ins_242_aller_a_la_partie_exacte_sans_changer_la_portee(cx: &mut TestAppContext) {
    use inser_agents::review::code_lines::DiffFile;
    use inser_agents::review::files::compare::{DiffCompare, DiffScope, ScopeState, ScopeView, TaskDiff};
    use inser_core::git::compare::{Bound, LocalSummary, Part};
    let b = Cached::new(cx, false);
    cx.update(|cx| {
        let rows = (1..=35).map(|i| json!({"kind":"+","a":null,"b":i,"text":"texte"})).collect::<Vec<_>>();
        let f = DiffFile::from_harness(&serde_json::from_value(json!({
            "path":"src/index.rs", "status":"M", "binary":false, "add":35, "del":0, "lines":rows
        })).unwrap());
        let files = [Part::Staged, Part::Unstaged].map(|part| DiffFile { part: Some(part), ..f.clone() }).to_vec();
        let scope = DiffScope::Local;
        let state = ScopeState::Ready(ScopeView {
            checkout: None, repo: B.into(), scope: scope.clone(), private: false, turn: None,
            base: Bound { label: "HEAD".into(), oid: Some("a".repeat(40)), ancestor_of: None },
            head: Bound { label: "working tree".into(), oid: None, ancestor_of: None },
            files, files_omitted: 0, local: LocalSummary::default(), worktree_stamp: Some(5),
        });
        DiffCompare::global(cx).update(cx, |d, cx| {
            d.tasks.insert(SECOND.into(), TaskDiff { scope, state });
            cx.notify();
        });
    });
    b.all(cx);
    b.frame(cx, |w, cx| {
        for (row, part) in [("diff-all-file-1-0", "Staged"), ("diff-all-file-1-1", "Modified")] {
            let row = w.find(row);
            let title = row.label().unwrap();
            assert!(title.contains("Uncommitted") && title.contains(part) && title.contains("src/index.rs"), "{title}");
        }
        w.press("end", cx);
        w.press("enter", cx);
    });
    b.frame(cx, |w, cx| {
        assert!(w.try_find("diff-all-panes").is_none());
        assert_eq!(b.store.read(cx).active_pane(), 1);
        assert_eq!(DiffCompare::global(cx).read(cx).diff_of(SECOND).scope, DiffScope::Local);
        assert!(w.find("diff-file:unstaged:src/index.rs").visible());
        assert!(b.panel.read(cx).change_panes.focus.is_focused(w));
        let drafts = DraftsStore::global(cx);
        assert_eq!(drafts.read(cx).draft(FIRST), Draft::text("Texte A"));
        assert_eq!(drafts.read(cx).draft(SECOND), Draft::text("Texte B"));
    });
}

struct Panes {
    window: AnyWindowHandle,
    panel: Entity<ContextPanel>,
    store: Entity<AgentsStore>,
    mock: MockHarness,
}

impl Panes {
    fn open(cx: &mut TestAppContext, bash: bool) -> Self {
        Self::with_sessions(cx, bash, None)
    }

    fn with_sessions(cx: &mut TestAppContext, bash: bool, restored: Option<[&'static str; 2]>) -> Self {
        let [first, second] = restored.unwrap_or([A, B]);
        let mock = MockHarness::new(MockOptions::instant());
        mock.set_override("harness_changes", Some(Arc::new(move |params, _| {
            let (repo, count) = match params["taskId"].as_str().unwrap() {
                FIRST => (first, 1),
                SECOND => (second, 2),
                other => panic!("unexpected session {other}"),
            };
            let lines = (1..=count).map(|i| json!({"kind":"+","a":null,"b":i,"text":format!("prix = {i}")})).collect::<Vec<_>>();
            let data = json!({
                "state":"ready", "repo":repo, "base":"", "truncated":false,
                "files":[{"path":"app.py","status":"A","binary":false,"add":count,"del":0,"lines":lines}]
            });
            Box::pin(async move { Ok(data) })
        })));
        let (window, panel, store) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_agents_ui::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.connected = true;
                s.view = View::Sessions;
                s.context_open = true;
                s.panes = vec![FIRST.into(), SECOND.into()];
                s.layout = Layout::Cols;
                s.bash = bash;
                s.rpc_protocol = Some(4);
                for (id, repo, title) in [(FIRST, first, "Pomme"), (SECOND, second, "Cerise")] {
                    let task = if restored.is_some() {
                        past_tasks(&[JournalEvent {
                            seq: 1, ts_ms: 1, task_id: id.into(), turn: None, kind: "task.created".into(),
                            payload: json!({"repo":repo, "engine":"codex"}).as_object().unwrap().clone(),
                        }]).pop().unwrap()
                    } else {
                        serde_json::from_value(json!({"taskId":id, "repo":repo, "engine":"codex", "state":"idle"})).unwrap()
                    };
                    s.tasks.insert(id.into(), task);
                    s.catalog.entry(id.into()).or_default().title = Some(title.into());
                }
                s
            });
            AgentsStore::set_global(cx, store.clone());
            DraftsStore::global(cx).update(cx, |drafts, cx| {
                drafts.set_draft(FIRST, Draft::text("Texte A"), cx);
                drafts.set_draft(SECOND, Draft::text("Texte B"), cx);
            });
            ReviewTabs::global(cx).update(cx, |tabs, _| {
                tabs.sets.insert(FIRST.into(), TabSet { open: vec![ReviewTab::Changes], active: 0 });
                tabs.sets.insert(SECOND.into(), TabSet { open: vec![ReviewTab::Files], active: 0 });
            });
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(320.), px(560.)) })),
                ..Default::default()
            };
            let (window, panel) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| ContextPanel::new(w, cx))).unwrap();
            (window, panel, store)
        });
        let app = Self { window, panel, store, mock };
        app.frame(cx, |_, _| {});
        app
    }

    fn frame<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        cx.run_until_parked();
        let result = cx.update_window(self.window, |_, w, cx| {
            w.render_frame(cx);
            w.render_frame(cx);
            f(w, cx)
        }).unwrap();
        cx.run_until_parked();
        result
    }

    fn selected(&self, cx: &mut TestAppContext, expected: &str, count: usize) {
        self.frame(cx, |w, cx| {
            let s = self.store.read(cx);
            assert_eq!(s.panes, [FIRST, SECOND]);
            assert_eq!(s.shown_panes()[s.active_pane()], expected);
            assert_eq!(self.panel.read(cx).shown.as_ref().unwrap(), &(expected.into(), "changes".into()));
            assert_eq!(active_tab(&ReviewTabs::global(cx).read(cx).tabs(expected)), &ReviewTab::Changes);
            let drafts = DraftsStore::global(cx);
            assert_eq!(drafts.read(cx).draft(FIRST), Draft::text("Texte A"));
            assert_eq!(drafts.read(cx).draft(SECOND), Draft::text("Texte B"));
            assert!(w.find("diff-file:app.py").label().unwrap().contains(&format!("+{count} ")));
            assert!(w.try_find("menu").is_none());
        });
    }
}

#[gpui_kit::test]
fn dev_ins_210_kernel_choisit_entre_deux_app_py_sans_transfert(cx: &mut TestAppContext) {
    let app = Panes::open(cx, false);
    app.selected(cx, FIRST, 1);
    app.frame(cx, |w, cx| {
        assert_eq!(w.find("diff-session").label(), Some("Changes in pane 1 · api · Pomme"));
        w.click("diff-session", cx);
    });
    app.frame(cx, |w, cx| {
        assert_eq!(w.find("menu-top-0").label(), Some("Pane 1 · api · Pomme"));
        assert_eq!(w.find("menu-top-1").label(), Some("Pane 2 · client · verger · Cerise"));
        w.click("menu-top-1", cx);
    });
    app.selected(cx, SECOND, 2);
    app.frame(cx, |w, cx| {
        assert_eq!(w.find("diff-session").label(), Some("Changes in pane 2 · client · verger · Cerise"));
        assert!(ReviewTabs::global(cx).read(cx).tabs(SECOND).open.contains(&ReviewTab::Files));
        w.click("diff-session", cx);
    });
    app.frame(cx, |w, cx| w.click("menu-top-0", cx));
    app.selected(cx, FIRST, 1);
    let reads = app.mock.calls_to("harness_changes");
    assert_eq!(reads.iter().map(|p| p["taskId"].as_str().unwrap()).collect::<Vec<_>>(), [FIRST, SECOND, FIRST]);
    for method in ["harness_send", "harness_start", "harness_apply", "harness_rebase"] {
        assert!(app.mock.calls_to(method).is_empty());
    }
}

#[gpui_kit::test]
fn dev_ins_210_bash_choix_au_clavier_et_echap(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let app = Panes::open(cx, true);
        app.frame(cx, |w, cx| {
            let button = w.find("diff-session");
            assert_eq!(button.label(), Some("Changements du volet 1 · api · Pomme"));
            assert!(button.bounds().right() <= px(320.) && button.bounds().bottom() <= w.find("diff-scope").bounds().top());
            w.click("diff-session", cx);
        });
        app.frame(cx, |w, cx| w.press("escape", cx));
        app.selected(cx, FIRST, 1);
        app.frame(cx, |w, cx| w.press("space", cx));
        app.frame(cx, |w, cx| {
            assert_eq!(w.find("menu-top-1").label(), Some("Volet 2 · client · verger · Cerise"));
            w.press("down", cx);
            w.press("enter", cx);
        });
        app.selected(cx, SECOND, 2);
        app.frame(cx, |w, cx| w.press("enter", cx));
        app.frame(cx, |w, cx| {
            w.press("up", cx);
            w.press("enter", cx);
        });
        app.selected(cx, FIRST, 1);
    });
}

fn deux_sessions_en_veille(cx: &mut TestAppContext, bash: bool, repos: [&'static str; 2]) {
    let app = Panes::with_sessions(cx, bash, Some(repos));
    app.frame(cx, |w, cx| {
        assert!(app.store.read(cx).tasks.values().all(|task| task.state == TaskState::Closed));
        w.click("diff-session", cx);
    });
    app.frame(cx, |w, cx| w.click("menu-top-1", cx));
    app.selected(cx, SECOND, 2);
    app.store.update(cx, |s, cx| {
        assert!(s.tasks.values().all(|task| task.state == TaskState::Closed));
        s.close_pane(1, cx);
    });
    app.frame(cx, |w, cx| {
        assert_eq!(app.store.read(cx).shown_panes(), [FIRST]);
        assert!(w.try_find("diff-session").is_none());
    });
    for method in ["harness_start", "harness_resume", "harness_send"] {
        assert!(app.mock.calls_to(method).is_empty());
    }
}

#[gpui_kit::test]
fn dev_ins_210_kernel_copies_en_veille(cx: &mut TestAppContext) {
    deux_sessions_en_veille(cx, false, ["/test/api.worktrees/verger", "/test/api.worktrees/jardin"]);
}

#[gpui_kit::test]
fn dev_ins_210_bash_dossiers_en_veille(cx: &mut TestAppContext) {
    deux_sessions_en_veille(cx, true, ["/test/api", "/test/client"]);
}

#[gpui_kit::test]
fn dev_ins_210_pas_de_choix_hors_des_volets_ouverts(cx: &mut TestAppContext) {
    let app = Panes::open(cx, false);
    let absent = |cx: &mut TestAppContext| app.frame(cx, |w, _| assert!(w.try_find("diff-session").is_none()));
    app.store.update(cx, |s, cx| {
        s.deleting.insert(SECOND.into());
        cx.notify();
    });
    absent(cx);
    app.store.update(cx, |s, cx| {
        s.deleting.remove(SECOND);
        s.layout = Layout::One;
        cx.notify();
    });
    absent(cx);
    app.store.update(cx, |s, cx| {
        s.layout = Layout::Cols;
        s.tasks.shift_remove(SECOND);
        cx.notify();
    });
    absent(cx);
}

#[gpui_kit::test]
fn dev_ins_210_numero_avec_brouillon_intercale_et_focus(cx: &mut TestAppContext) {
    let app = Panes::open(cx, false);
    app.store.update(cx, |s, cx| {
        s.add_pane(cx);
        s.move_pane(2, 1, Layout::Cols, cx);
        s.focus_pane(0, cx);
    });
    app.frame(cx, |w, cx| {
        w.blur(cx);
        w.focus_next(cx);
        assert!(app.panel.read(cx).change_panes.focus.is_focused(w));
        w.press("enter", cx);
    });
    app.frame(cx, |w, cx| {
        assert_eq!(w.find("menu-top-1").label(), Some("Pane 3 · client · verger · Cerise"));
        assert!(w.try_find("menu-top-2").is_none());
        w.click("menu-top-1", cx);
    });
    app.selected(cx, SECOND, 2);
    app.frame(cx, |w, cx| {
        assert!(app.panel.read(cx).change_panes.focus.is_focused(w));
        assert_eq!(app.store.read(cx).active_position(), 2);
        w.focus_next(cx);
        assert!(!app.panel.read(cx).change_panes.focus.is_focused(w));
        assert!(app.panel.read(cx).contains_focus(w, cx));
    });
}

#[gpui_kit::test]
fn dev_ins_210_une_proposition_perimee_ne_change_rien(cx: &mut TestAppContext) {
    let app = Panes::open(cx, false);
    for reason in ["connexion", "dossier actif", "destination", "profil", "client"] {
        app.frame(cx, |w, cx| w.click("diff-session", cx));
        app.frame(cx, |w, cx| {
            let old = app.panel.read(cx).menu.as_ref().unwrap().choices.clone().unwrap();
            // Juste après le clic, avant le prochain rendu, la destination change.
            app.store.update(cx, |s, cx| match reason {
                "connexion" => s.epoch += 1,
                "dossier actif" => s.tasks.get_mut(FIRST).unwrap().repo.push_str("-bis"),
                "destination" => s.tasks.get_mut(SECOND).unwrap().repo.push_str("-bis"),
                "profil" => s.bash = true,
                _ => set_harness_client(cx, Some(HarnessClient::new(app.mock.clone()))),
            });
            app.panel.update(cx, |panel, cx| {
                panel.select_change_pane(&old, Some(1), w, cx);
                cx.notify();
            });
            assert_eq!(app.store.read(cx).active_pane(), 0, "{reason}");
            assert!(app.store.read(cx).changes_focus.is_none(), "{reason}");
        });
        app.frame(cx, |w, _| assert!(w.try_find("menu").is_none(), "{reason}"));
    }
    assert_eq!(app.mock.calls_to("harness_changes").len(), 1);
}

#[gpui_kit::test]
fn dev_ins_210_fenetre_detachee_et_retrait_de_la_destination(cx: &mut TestAppContext) {
    let app = Panes::open(cx, true);
    app.frame(cx, |w, cx| w.click("diff-session", cx));
    let (other, _) = cx.update(|cx| gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| {
        cx.new(|cx| ContextPanel::for_session(FIRST.to_owned(), w, cx))
    }).unwrap());
    cx.update_window(other, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("diff-session").is_none());
        let old = app.panel.read(cx).menu.as_ref().unwrap().choices.clone().unwrap();
        app.panel.update(cx, |panel, cx| panel.select_change_pane(&old, Some(1), w, cx));
        assert_eq!(app.store.read(cx).active_pane(), 0);
    }).unwrap();
    app.store.update(cx, |s, cx| assert!(s.detach_session(SECOND, cx)));
    app.frame(cx, |w, cx| {
        assert!(w.try_find("menu").is_none() && w.try_find("diff-session").is_none());
        assert!(app.panel.read(cx).tabs_focus().is_focused(w));
        assert_eq!(app.store.read(cx).shown_panes(), [FIRST]);
        assert!(app.store.read(cx).changes_focus.is_none());
    });
}

#[gpui_kit::test]
fn dev_ins_210_copie_geree_sans_identifiant_brut_ni_lecture_au_survol(cx: &mut TestAppContext) {
    let app = Panes::open(cx, false);
    app.store.update(cx, |s, cx| {
        s.tasks.get_mut(SECOND).unwrap().repo = format!("/test/api.worktrees/kernel-{SECOND}");
        s.catalog.get_mut(SECOND).unwrap().title = None;
        cx.notify();
    });
    app.frame(cx, |w, cx| w.click("diff-session", cx));
    app.frame(cx, |w, cx| {
        let row = w.find("menu-top-1");
        assert_eq!(row.label(), Some("Pane 2 · api · project copy · Untitled session"));
        assert_eq!(row.label(), row.description());
        w.hover("menu-top-1", cx);
    });
    app.frame(cx, |w, cx| w.click("diff-session", cx));
    app.selected(cx, FIRST, 1);
    assert_eq!(app.mock.calls_to("harness_changes").len(), 1);
}
