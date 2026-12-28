//! L'onglet Changements assemblé : la barre et ses mesures, les menus, l'arbre, les états, les actions.

use std::cell::RefCell;
use std::sync::Arc;

use futures::FutureExt as _;
use futures::channel::oneshot;
use futures::future::LocalBoxFuture;
use gpui_kit::{AnyWindowHandle, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{DiffKind, DiffLine, FlagSource, FlagStage, FlagView, HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::review::copy::Workspace;
use inser_agents::review::files::compare::{CompareSource, TaskDiff};
use inser_agents::review::panel::SessionPanel;
use inser_agents::review::tabs::{ReviewTab, ReviewTabs, TabSet};
use inser_agents::store::{HarnessLink, View};
use inser_core::git::compare::{Ahead, Bound, ChangeStatus, CommitRef, ComparedFile, ComparedLine, Comparison, LocalSummary, Omitted, Part, Refs, Scope, Whole};
use inser_core::i18n::{Language, with_language};
use serde_json::json;

use super::*;
use crate::context_panel::ContextPanel;

const ID: &str = "tache";
const BASE: &str = "0000000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const POINT: &str = "1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[gpui_kit::test]
fn dev_ins_235_le_menu_et_le_clavier_visent_les_changements_du_panneau(cx: &mut TestAppContext) {
    struct Page {
        tab: Entity<ChangesTab>,
        thread: usize,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().flex().key_context(crate::KEY_CONTEXT)
                .on_action(cx.listener(|page, _: &crate::FindInThread, _, _| page.thread += 1))
                .child(self.tab.clone())
        }
    }

    let (window, page) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        inser_agents_ui::init(cx);
        let parent = inser_ui::keys::binding("ctrl-f", crate::FindInThread, Some(crate::KEY_CONTEXT), cx);
        cx.bind_keys([parent]);
        let store = cx.new(|_| {
            let mut store = AgentsStore::empty();
            store.tasks.insert(ID.into(), serde_json::from_value(json!({"taskId": ID, "repo": "/w/depot", "engine": "codex", "state": "idle"})).unwrap());
            let data = changes(ChangesState::Ready, vec![file("verger.py"), file("poire.py")]);
            store.changes.insert(ID.into(), ChangesSlot::Ready { data });
            store
        });
        AgentsStore::set_global(cx, store);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(360.), px(480.)) })),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |w, cx| {
            let tab = cx.new(|cx| ChangesTab::new(ID.into(), w, cx));
            cx.new(|_| Page { tab, thread: 0 })
        }).unwrap()
    });
    let shortcut = inser_ui::keys::keystrokes_for("ctrl-f", cfg!(target_os = "macos"));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("diff-more", cx);
        w.render_frame(cx);
        let action = (0..20).map(|i| SharedString::from(format!("menu-top-{i}")))
            .find(|id| w.try_find(id.clone()).is_some_and(|e| e.label() == Some("Find in changes")))
            .expect("la recherche doit être disponible même avec tous les fichiers repliés");
        w.click(action, cx);
        w.render_frame(cx);
        w.input("après", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("diff-find-count").label(), Some("1 of 2"));
        w.press("escape", cx);
        w.render_frame(cx);
        w.press(&shortcut, cx);
        w.render_frame(cx);
        assert_eq!(page.read(cx).thread, 0);
        assert!(w.try_find("diff-find").is_some());
        w.click("diff-find-close", cx);
        w.render_frame(cx);
        assert!(w.try_find("diff-find").is_none());
    }).unwrap();
}

fn file(path: &str) -> FileChange {
    let line = |kind, a, b, text: &str| DiffLine { kind, a, b, text: text.into() };
    let lines = vec![
        line(DiffKind::Del, Some(1), None, "avant"),
        line(DiffKind::Add, None, Some(1), "après"),
        line(DiffKind::Add, None, Some(2), "encore"),
    ];
    FileChange { old_path: None, path: path.into(), status: FileStatus::M, add: 2, del: 1, binary: false, lines }
}

fn changes(state: ChangesState, files: Vec<FileChange>) -> Changes {
    Changes {
        roots: None,
        state,
        repo: "/w/depot".into(),
        base: BASE.into(),
        checkpoint: Some(POINT.into()),
        applied: None,
        apply_recovery: None,
        assembly_recovery: None,
        files,
        truncated: false,
    }
}

type Call = (Scope, u64, Option<oneshot::Sender<Result<Comparison, String>>>);

/// Un accès Git dont le test donne les comparaisons ; deux branches, un commit.
#[derive(Clone, Default)]
struct Held {
    calls: Rc<RefCell<Vec<Call>>>,
    refs: Rc<RefCell<Option<Refs>>>,
    unavailable: Rc<RefCell<Option<String>>>,
    reads: Rc<std::cell::Cell<usize>>,
}

impl CompareSource for Held {
    fn compare(&self, _: String, scope: Scope, generation: u64, _: &App) -> LocalBoxFuture<'static, Result<Comparison, String>> {
        let (tx, rx) = oneshot::channel();
        self.calls.borrow_mut().push((scope, generation, Some(tx)));
        rx.map(|r| r.unwrap_or_else(|_| Err("annulé".into()))).boxed_local()
    }

    fn refs(&self, _: String, _: &App) -> LocalBoxFuture<'static, Result<Refs, String>> {
        self.reads.set(self.reads.get() + 1);
        if let Some(reason) = self.unavailable.borrow().clone() {
            return futures::future::ready(Err(reason)).boxed_local();
        }
        if let Some(refs) = self.refs.borrow().clone() {
            return futures::future::ready(Ok(refs)).boxed_local();
        }
        let refs = Refs {
            current: Some("feature/facture".into()),
            default: Some("refs/heads/main".into()),
            branches: vec!["feature/facture".into(), "main".into()],
            remotes: vec![],
            commits: vec![CommitRef { oid: "abcdef0123456789".into(), subject: "Arrondi des totaux".into(), committed_at_ms: None }],
            commits_truncated: false,
            ahead: Some(Ahead { reference: "refs/heads/main".into(), count: 2 }),
        };
        futures::future::ready(Ok(refs)).boxed_local()
    }
}

impl Held {
    fn answer(&self, index: usize, files: Vec<ComparedFile>) {
        let (scope, generation, tx) = {
            let mut calls = self.calls.borrow_mut();
            (calls[index].0.clone(), calls[index].1, calls[index].2.take())
        };
        let bound = |label: &str, oid: &str| Bound { label: label.into(), oid: Some(oid.into()), ancestor_of: None };
        let mut answer = Comparison {
            repo: "/w/depot".into(), scope, generation, base: bound("main", BASE), head: bound("HEAD", POINT), files, files_omitted: 0,
            local: LocalSummary { staged: 1, unstaged: 0, untracked: 2, conflicted: 0 }, worktree_stamp: None, private: false,
        };
        match &answer.scope {
            Scope::BranchFolder { reference } => {
                answer.base.label.clone_from(reference);
                answer.base.ancestor_of = Some(BASE.into());
                answer.head = Bound { label: tr("working tree", "copie de travail").into(), oid: None, ancestor_of: None };
                answer.local = LocalSummary::default();
                answer.worktree_stamp = Some(5);
            }
            Scope::SingleCommit { id } => {
                answer.base.label = tr("first parent", "premier parent").into();
                answer.head = bound(id, id);
            }
            _ => {}
        }
        let _ = tx.expect("une réponse").send(Ok(answer));
    }
}

/// L'onglet tel que le panneau le monte : caché, il garde son état sans être rendu.
struct Host {
    tab: Entity<ChangesTab>,
    shown: bool,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().children(self.shown.then(|| self.tab.clone()))
    }
}

struct Panel<T = MockHarness> {
    window: AnyWindowHandle,
    host: Entity<Host>,
    tab: Entity<ChangesTab>,
    store: Entity<AgentsStore>,
    held: Held,
    mock: T,
}

impl Panel {
    fn new(cx: &mut TestAppContext, width: f32, slot: Option<ChangesSlot>) -> Self {
        let mock = MockHarness::new(MockOptions::instant());
        Self::open(cx, width, slot, Some(HarnessClient::new(mock.clone())), mock)
    }

    fn ready(cx: &mut TestAppContext, width: f32, files: &[&str]) -> Self {
        Self::new(cx, width, Some(ChangesSlot::Ready { data: changes(ChangesState::Ready, files.iter().map(|p| file(p)).collect()) }))
    }

    /// La recherche ne dépend que du relevé fourni, sans client RPC.
    fn history(cx: &mut TestAppContext) -> Panel<()> {
        let slot = ChangesSlot::Ready { data: changes(ChangesState::Ready, vec![file("a.rs")]) };
        Panel::open(cx, 720., Some(slot), None, ())
    }
}

impl<T> Panel<T> {
    fn open(cx: &mut TestAppContext, width: f32, slot: Option<ChangesSlot>, client: Option<HarnessClient>, mock: T) -> Self {
        let held = Held::default();
        let (window, host, tab, store) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, client);
            inser_agents_ui::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.link = HarnessLink::Ready;
                s.tasks.insert(ID.into(), serde_json::from_value(json!({"taskId": ID, "repo": "/w/depot", "engine": "codex", "state": "idle"})).unwrap());
                s.changes.extend(slot.map(|slot| (ID.to_string(), slot)));
                s
            });
            AgentsStore::set_global(cx, store.clone());
            DiffCompare::global(cx).update(cx, |d, cx| d.set_source(Some(Rc::new(held.clone())), cx));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(width), px(700.0)) })),
                ..Default::default()
            };
            let (window, host) = gpui_kit::open_window(options, cx, |w, cx| {
                let tab = cx.new(|cx| ChangesTab::new(ID.into(), w, cx));
                cx.new(|_| Host { tab, shown: true })
            })
            .unwrap();
            let tab = host.read(cx).tab.clone();
            (window, host, tab, store)
        });
        let panel = Self { window, host, tab, store, held, mock };
        panel.settle(cx);
        panel
    }

    fn settle(&self, cx: &mut TestAppContext) {
        cx.run_until_parked();
        self.frame(cx, |w, cx| w.render_frame(cx));
        cx.run_until_parked();
    }

    fn frame<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        cx.update_window(self.window, |_, w, cx| {
            w.render_frame(cx);
            f(w, cx)
        })
        .unwrap()
    }

    fn click(&self, cx: &mut TestAppContext, id: impl Into<gpui_kit::ElementId>) {
        self.frame(cx, |w, cx| w.click(id, cx));
        self.settle(cx);
    }

    fn slot(&self, cx: &mut TestAppContext, slot: ChangesSlot) {
        self.store.update(cx, |s, cx| {
            s.changes.insert(ID.into(), slot);
            cx.notify();
        });
        self.settle(cx);
    }

    /// L'entrée d'un menu ouvert, par son libellé.
    fn pick(&self, cx: &mut TestAppContext, prefix: &str, label: &str) {
        let id = self.frame(cx, |w, _| {
            (0..20)
                .map(|i| SharedString::from(format!("menu-{prefix}-{i}")))
                .find(|id| w.try_find(id.clone()).is_some_and(|e| e.label() == Some(label)))
                .unwrap_or_else(|| panic!("« {label} » absent du menu"))
        });
        self.click(cx, id);
    }

    fn labels(&self, cx: &mut TestAppContext, prefix: &str) -> Vec<(String, bool)> {
        self.frame(cx, |w, _| {
            (0..20)
                .filter_map(|i| w.try_find(SharedString::from(format!("menu-{prefix}-{i}"))))
                .map(|e| (e.label().unwrap_or_default().to_string(), e.disabled() != Some(true)))
                .collect()
        })
    }

    /// La fin d'un tour : le diff de session est relu, au point `head`.
    fn turn_ends(&self, cx: &mut TestAppContext, head: &str) {
        let data = self.store.read_with(cx, |s, _| s.changes[ID].data().unwrap().clone());
        self.slot(cx, ChangesSlot::Loading { data: Some(data.clone()) });
        self.slot(cx, ChangesSlot::Ready { data: Changes { checkpoint: Some(head.into()), ..data } });
    }

    /// La fenêtre passe derrière une autre application, puis revient.
    fn away_and_back(&self, cx: &mut TestAppContext) {
        gpui_kit::VisualTestContext::from_window(self.window, cx).deactivate_window();
        cx.update_window(self.window, |_, w, _| w.activate_window()).unwrap();
        self.settle(cx);
    }

    fn choose(&self, cx: &mut TestAppContext, scope: DiffScope) {
        self.tab.update(cx, |t, cx| t.choose(scope, cx));
        self.settle(cx);
    }

    fn comparisons(&self) -> usize {
        self.held.calls.borrow().len()
    }

    fn label(&self, cx: &mut TestAppContext, id: &'static str) -> Option<String> {
        self.frame(cx, |w, _| w.try_find(id).and_then(|e| e.label().map(str::to_string)))
    }

    fn scope(&self, cx: &mut TestAppContext) -> DiffScope {
        cx.update(|cx| DiffCompare::global(cx).read(cx).diff_of(ID).scope.clone())
    }

    fn search_ref(&self, cx: &mut TestAppContext, kind: RefKind, fragment: &str) {
        self.click(cx, "diff-scope");
        let (menu, other) = match kind {
            RefKind::Branch | RefKind::BranchFolder => {
                let prefix = if kind == RefKind::Branch { "History vs " } else { "Changes vs " };
                let label = self.labels(cx, "top").into_iter().find(|(text, _)| text.starts_with(prefix)).unwrap().0;
                (label, "Other branch…")
            }
            RefKind::SingleCommit => ("Single commit".to_string(), "Other commit…"),
            RefKind::Commit => ("Since commit".to_string(), "Other commit…"),
        };
        self.pick(cx, "top", &menu);
        self.pick(cx, "sub", other);
        self.frame(cx, |w, cx| w.input(fragment, cx));
        self.settle(cx);
    }

    fn press_ref(&self, cx: &mut TestAppContext, key: &str) {
        self.frame(cx, |w, cx| w.press(key, cx));
        self.settle(cx);
    }

    fn reread_refs(&self, cx: &mut TestAppContext, refs: Refs) {
        *self.held.refs.borrow_mut() = Some(refs);
        cx.update(|cx| DiffCompare::global(cx).update(cx, |d, cx| d.load_refs(ID, true, cx))).detach();
        self.settle(cx);
    }
}

#[gpui_kit::test]
fn dev_ins_254_le_menu_et_la_recherche_donnent_le_sujet_complet(cx: &mut TestAppContext) {
    let p = Panel::history(cx);
    let subject = format!("{} · fin précise", "révision ".repeat(35));
    let date = inser_agents::zone::to_local(&inser_agents::zone::LocalZone, 1_700_000_000_000).format("%b %-d, %Y").to_string();
    p.reread_refs(cx, Refs {
        commits: vec![CommitRef { oid: POINT.into(), subject: subject.clone(), committed_at_ms: Some(1_700_000_000_000) }],
        ..Refs::default()
    });
    p.click(cx, "diff-scope");
    p.pick(cx, "top", "Single commit");
    p.frame(cx, |w, _| {
        let row = w.find("menu-sub-1");
        let title = row.description().unwrap_or_default();
        assert!(title.contains(&subject) && title.contains(POINT) && title.contains(&date), "{title}");
    });
    p.pick(cx, "sub", "Other commit…");
    p.frame(cx, |w, cx| w.input("precise", cx));
    p.press_ref(cx, "down");
    p.frame(cx, |w, _| {
        let row = w.find("diff-ref-match-0");
        assert!(row.description().unwrap_or_default().contains(&subject));
        assert!(row.label().unwrap_or_default().contains(&date));
    });
    p.press_ref(cx, "enter");
    assert_eq!(p.scope(cx), DiffScope::SingleCommit(POINT.into()));
}

#[gpui_kit::test]
fn dev_ins_254_vingt_propositions_et_identifiants_homonymes(cx: &mut TestAppContext) {
    let p = Panel::history(cx);
    let oid = |i| format!("abcdef0{i:033x}");
    let mut list = Refs {
        commits: (0..20).map(|i| CommitRef { oid: oid(i), subject: "Histoire".into(), committed_at_ms: None }).collect(),
        ..Refs::default()
    };
    p.reread_refs(cx, list.clone());
    p.search_ref(cx, RefKind::Commit, "histoire");
    assert!(!p.label(cx, "diff-ref-hint").unwrap().contains("20"));
    list.commits_truncated = true;
    p.reread_refs(cx, list);
    with_language(Language::French, || {
        assert!(p.label(cx, "diff-ref-hint").unwrap().contains("20 derniers commits"));
    });
    let reads = p.held.reads.get();
    cx.simulate_window_resize(p.window, size(px(300.), px(234.)));
    p.press_ref(cx, "up");
    p.frame(cx, |w, _| {
        let hint = w.find("diff-ref-hint");
        assert!(hint.label().unwrap().contains("20"), "{:?}", hint.label());
        assert!(hint.bounds().bottom() <= px(234.) && hint.bounds().size.height > px(20.), "{:?}", hint.bounds());
        let last = w.find("diff-ref-match-19");
        assert!(last.visible() && last.selected() == Some(true));
        assert!(last.bounds().bottom() <= hint.bounds().top());
        assert_eq!(last.label(), Some(format!("{} Histoire", oid(19)).as_str()));
        assert!(w.try_find("diff-ref-match-20").is_none());
    });
    p.press_ref(cx, "enter");
    assert_eq!(p.scope(cx), DiffScope::Commit(oid(19)));
    assert_eq!(p.held.reads.get(), reads);
}

#[gpui_kit::test]
fn dev_ins_255_le_refus_reste_lisible_dans_autre_commit(cx: &mut TestAppContext) {
    let p = Panel::history(cx);
    let why = "No original worktree identity was recorded. Use the Session diff or select a turn.";
    *p.held.unavailable.borrow_mut() = Some(why.into());
    p.reread_refs(cx, Refs::default());
    p.search_ref(cx, RefKind::SingleCommit, "abc");
    cx.simulate_window_resize(p.window, size(px(300.), px(234.)));
    p.frame(cx, |w, _| {
        let hint = w.find("diff-ref-hint");
        assert!(hint.label().unwrap_or_default().contains(why));
        assert!(hint.bounds().size.height > px(20.) && hint.bounds().bottom() <= px(234.), "{:?}", hint.bounds());
        assert!(w.try_find("diff-ref-match-0").is_none());
    });
    p.press_ref(cx, "enter");
    assert_eq!(p.comparisons(), 0);
    p.frame(cx, |w, cx| w.input("def0", cx));
    assert_eq!(p.label(cx, "diff-ref-hint").as_deref(), Some(why));
    p.press_ref(cx, "enter");
    assert_eq!(p.scope(cx), DiffScope::SingleCommit("abcdef0".into()));
}

#[gpui_kit::test]
fn dev_ins_227_le_menu_et_la_recherche_distinguent_les_homonymes(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540., &["a.rs"]);
    p.reread_refs(cx, Refs {
        default: Some("refs/remotes/origin/verger".into()),
        branches: vec!["origin/verger".into(), "wt/verger".into()],
        remotes: vec!["origin/verger".into(), "amont/verger".into(), "origin/oranger".into()],
        ..Refs::default()
    });
    let reads = p.held.reads.get();
    p.search_ref(cx, RefKind::BranchFolder, "origin/verger");
    assert_eq!(p.label(cx, "diff-ref-match-0").as_deref(), Some("origin/verger · Remote"));
    assert_eq!(p.label(cx, "diff-ref-match-1").as_deref(), Some("origin/verger · Local"));
    assert!(p.label(cx, "diff-ref-match-2").is_none());
    p.press_ref(cx, "enter");
    assert_eq!(p.comparisons(), 0, "une saisie ambiguë demande un choix explicite");
    p.press_ref(cx, "down");
    p.press_ref(cx, "enter");
    assert_eq!(p.scope(cx), DiffScope::BranchFolder("refs/remotes/origin/verger".into()));
    assert_eq!(p.label(cx, "diff-branch").as_deref(), Some("Reference branch: origin/verger · Remote"));
    p.click(cx, "diff-branch");
    p.pick(cx, "top", "origin/verger · Local");
    assert_eq!(p.scope(cx), DiffScope::BranchFolder("refs/heads/origin/verger".into()));
    p.search_ref(cx, RefKind::Branch, "amont/verger");
    p.click(cx, "diff-ref-match-0");
    assert_eq!(p.scope(cx), DiffScope::Branch("refs/remotes/amont/verger".into()));
    p.search_ref(cx, RefKind::Branch, "origin/oranger");
    p.press_ref(cx, "enter");
    assert_eq!(p.scope(cx), DiffScope::Branch("refs/remotes/origin/oranger".into()));
    p.search_ref(cx, RefKind::Branch, "refs/heads/origin/verger");
    p.press_ref(cx, "enter");
    assert_eq!(p.scope(cx), DiffScope::Branch("refs/heads/origin/verger".into()));
    assert_eq!(p.held.reads.get(), reads);
}

#[gpui_kit::test]
fn dev_ins_227_une_distante_disparue_ne_devient_pas_une_locale(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540., &["a.rs"]);
    p.reread_refs(cx, Refs { remotes: vec!["origin/verger".into()], ..Refs::default() });
    p.search_ref(cx, RefKind::Branch, "verger");
    p.press_ref(cx, "down");
    with_language(Language::French, || {
        assert_eq!(p.label(cx, "diff-ref-match-0").as_deref(), Some("origin/verger · Distante"));
    });
    p.reread_refs(cx, Refs { branches: vec!["origin/verger".into()], ..Refs::default() });
    p.press_ref(cx, "enter");
    assert_eq!(p.scope(cx), DiffScope::Session);
    p.frame(cx, |w, _| assert_eq!(w.find("diff-ref-go").disabled(), Some(true)));
}

#[gpui_kit::test]
fn dev_ins_170_branche_par_fragment_depuis_le_menu(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540.0, &["a.rs"]);
    p.search_ref(cx, RefKind::Branch, "FACTu");
    assert_eq!(p.label(cx, "diff-ref-match-0").as_deref(), Some("feature/facture"));
    assert_eq!(p.comparisons(), 0);
    p.click(cx, "diff-ref-match-0");
    assert_eq!(p.scope(cx), DiffScope::Branch("refs/heads/feature/facture".into()));
    assert_eq!(p.comparisons(), 1);
}

#[gpui_kit::test]
fn dev_ins_170_commit_par_sujet_ou_identifiant(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540.0, &["a.rs"]);
    for query in ["TotAU", "12345"] {
        p.search_ref(cx, RefKind::Commit, query);
        assert_eq!(p.label(cx, "diff-ref-match-0").as_deref(), Some("abcdef0 Arrondi des totaux"));
        p.press_ref(cx, "down");
        p.press_ref(cx, "enter");
        assert_eq!(p.scope(cx), DiffScope::Commit("abcdef0123456789".into()));
        assert!(p.label(cx, "diff-ref").is_none());
    }
    assert_eq!(p.comparisons(), 2);
}

#[gpui_kit::test]
fn dev_ins_170_saisie_exacte_independante_ou_annulation(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540., &["a.rs"]);
    p.search_ref(cx, RefKind::Branch, "fact");
    p.frame(cx, |w, _| assert_eq!(w.find("diff-ref-match-0").selected(), Some(false)));
    p.press_ref(cx, "enter");
    assert_eq!(p.scope(cx), DiffScope::Branch("fact".into()), "aucune suggestion sélectionnée implicitement");
    p.search_ref(cx, RefKind::Branch, "origine/ailleurs");
    assert!(p.label(cx, "diff-ref-match-0").is_none());
    p.click(cx, "diff-ref-go");
    assert_eq!(p.scope(cx), DiffScope::Branch("origine/ailleurs".into()));
    p.search_ref(cx, RefKind::Branch, "feature");
    p.press_ref(cx, "down");
    p.frame(cx, |w, cx| w.input("/autre", cx));
    p.press_ref(cx, "enter");
    assert_eq!(p.scope(cx), DiffScope::Branch("feature/autre".into()));
    for rejected in ["--help".to_owned(), "x".repeat(257)] {
        p.search_ref(cx, RefKind::Branch, &rejected);
        p.press_ref(cx, "enter");
        p.frame(cx, |w, _| assert_eq!(w.find("diff-ref-go").disabled(), Some(true)));
        p.press_ref(cx, "escape");
        assert!(p.label(cx, "diff-ref").is_none());
    }
    assert_eq!(p.comparisons(), 3);
}

#[gpui_kit::test]
fn dev_ins_170_limites_cache_et_fenetre_etroite(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 680., &["a.rs"]);
    let branch = |i| format!("feature/facture-{i:02}");
    let oid = |i| format!("{i:07x}1234567890abcdef1234567890abcdef1");
    p.reread_refs(cx, Refs {
        branches: (0..=50).map(branch).collect(),
        commits: (0..=20).map(|i| CommitRef {
            oid: oid(i), subject: if i >= 19 { "Décompte".into() } else { format!("Changement {i}") },
            committed_at_ms: None,
        }).collect(),
        ..Refs::default()
    });
    let reads = p.held.reads.get();
    p.search_ref(cx, RefKind::Branch, "facture");
    cx.simulate_window_resize(p.window, size(px(300.), px(234.)));
    p.press_ref(cx, "up");
    p.frame(cx, |w, _| {
        let popup = w.find("diff-ref").bounds();
        assert!(popup.left() >= px(0.) && popup.top() >= px(0.) && popup.right() <= px(300.) && popup.bottom() <= px(234.), "{popup:?}");
        let last = w.find("diff-ref-match-49");
        assert_eq!(last.selected(), Some(true));
        assert!(last.visible() && last.bounds().bottom() <= popup.bottom(), "{:?}", last.bounds());
        assert!(w.try_find("diff-ref-match-50").is_none());
    });
    p.press_ref(cx, "down");
    p.frame(cx, |w, _| assert_eq!(w.find("diff-ref-match-0").selected(), Some(true)));
    p.press_ref(cx, "up");
    p.press_ref(cx, "enter");
    assert_eq!(p.scope(cx), DiffScope::Branch(format!("refs/heads/{}", branch(49))));
    cx.simulate_window_resize(p.window, size(px(680.), px(700.)));
    p.search_ref(cx, RefKind::Commit, "decompte");
    assert_eq!(p.label(cx, "diff-ref-match-0").as_deref(), Some("0000013 Décompte"));
    assert!(p.label(cx, "diff-ref-match-1").is_none());
    p.click(cx, "diff-ref-match-0");
    assert_eq!(p.scope(cx), DiffScope::Commit(oid(19)));
    assert_eq!(p.held.reads.get(), reads, "la saisie n'a relu ni branches ni commits");
}

#[gpui_kit::test]
fn dev_ins_170_choix_lie_a_la_reference_et_au_dossier(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540., &["a.rs"]);
    p.search_ref(cx, RefKind::Branch, "fact");
    p.press_ref(cx, "down");
    p.reread_refs(cx, Refs { branches: vec!["facteur".into(), "feature/facture".into()], ..Refs::default() });
    p.frame(cx, |w, _| assert_eq!(w.find("diff-ref-match-1").selected(), Some(true)));
    p.reread_refs(cx, Refs { branches: vec!["facteur".into(), "factuel".into()], ..Refs::default() });
    p.press_ref(cx, "enter");
    assert_eq!(p.comparisons(), 0, "une autre référence a pris la place du choix");
    p.frame(cx, |w, _| assert_eq!(w.find("diff-ref-go").disabled(), Some(true)));
    with_language(Language::French, || {
        assert_eq!(p.label(cx, "diff-ref-hint").as_deref(), Some("Le résultat a changé. Sélectionne à nouveau."));
    });
    p.press_ref(cx, "down");
    p.click(cx, "diff-ref-go");
    assert_eq!(p.scope(cx), DiffScope::Branch("refs/heads/facteur".into()));
    p.search_ref(cx, RefKind::Branch, "fact");
    let mut other = changes(ChangesState::Ready, vec![]);
    other.repo = "/w/autre".into();
    p.slot(cx, ChangesSlot::Ready { data: other });
    assert!(p.label(cx, "diff-ref").is_none() && p.label(cx, "diff-ref-match-0").is_none());
    p.search_ref(cx, RefKind::Branch, "fact");
    p.store.update(cx, |s, cx| {
        s.epoch += 1;
        cx.notify();
    });
    p.settle(cx);
    assert!(p.label(cx, "diff-ref").is_none());
    assert_eq!(p.comparisons(), 1);
}

/// Une seule barre de 28 px : portée à gauche, compteur, puis des boutons de 28 px séparés de 4 px ;
/// la liste commence 12 px plus bas. Au départ : session, unifié, retour à la ligne et espaces
/// ignorés, arbre fermé, fichiers repliés.
#[gpui_kit::test]
fn une_seule_barre_aux_mesures_de_t3_code(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540.0, &["src/lib/a.rs", "src/lib/b.rs"]);
    p.frame(cx, |w, _| {
        let bar = w.find("agents-changes-bar").bounds();
        assert_eq!((bar.size.height, bar.size.width), (px(28.0), px(540.0)));
        let ids = ["agents-changes-refresh", "diff-toggle-all", "diff-wrap", "diff-spaces", "diff-tree-toggle", "diff-more"];
        for id in ids {
            let b = w.find(id).bounds();
            assert_eq!((b.size.width, b.size.height, b.top()), (px(28.0), px(28.0), bar.top()), "{id}");
        }
        let gap = |a: &'static str, b: &'static str| w.find(b).bounds().left() - w.find(a).bounds().right();
        assert_eq!(gap("agents-changes-refresh", "diff-toggle-all"), px(4.0));
        assert_eq!(gap("diff-wrap", "diff-spaces"), px(4.0));
        assert_eq!(w.find("diff-more").bounds().right(), px(532.0));
        let scope = w.find("diff-scope");
        assert_eq!(scope.label(), Some("Diff scope: Session"));
        assert_eq!((scope.bounds().left(), scope.bounds().size.height), (px(8.0), px(28.0)));
        assert_eq!(w.find("agents-changes-totals").label(), Some("+4 −2 lines"));
        assert!(w.find("agents-changes-totals").bounds().left() > scope.bounds().right());
        // 12 px de vide, puis le premier en-tête (2 px de retrait de son survol).
        assert_eq!(w.find("diff-file:src/lib/a.rs").bounds().top() - bar.bottom(), px(12.0 + 2.0));
        // Fichiers repliés, arbre fermé, et rien d'autre entre la barre et la liste.
        assert!(w.try_find("diff-comment:src/lib/a.rs:R1").is_none());
        for gone in ["agents-changes-tree", "agents-changes-since", "agents-changes-actions", "diff-bounds", "diff-scopes", "review-notice"] {
            assert!(w.try_find(gone).is_none(), "{gone}");
        }
    });
    p.tab.read_with(cx, |t, cx| assert_eq!(*t.view.read(cx).prefs(), DiffPrefs::default()));
    // En français.
    with_language(Language::French, || {
        p.frame(cx, |w, _| {
            assert_eq!(w.find("diff-scope").label(), Some("Portée du diff : Session"));
            assert_eq!(w.find("diff-wrap").label(), Some("Retour à la ligne"));
            assert_eq!(w.find("diff-spaces").label(), Some("Ignorer les changements d'espaces"));
        });
    });
}

/// Chaque réglage de la barre agit et se garde ; sous 420 px, trois passent dans le menu « … ».
#[gpui_kit::test]
fn dev_ins_181_filtre_actif_et_compte_dans_la_portee(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540.0, &["total.ts", "total.test.ts", "vide.spec.ts"]);
    assert_eq!(p.label(cx, "diff-tests").as_deref(), Some("Hide test files"));
    p.click(cx, "diff-tests");
    assert_eq!(p.label(cx, "diff-tests").as_deref(), Some("Show 2 hidden test files"));
    assert_eq!(p.label(cx, "agents-changes-totals").as_deref(), Some("+2 −1 lines"));
    with_language(Language::French, || {
        assert_eq!(p.label(cx, "diff-tests").as_deref(), Some("Réafficher les 2 fichiers de test masqués"));
    });
    p.slot(cx, ChangesSlot::Ready { data: changes(ChangesState::Ready, vec![file("tests/nom.rs")]) });
    assert_eq!(p.label(cx, "diff-tests").as_deref(), Some("Show 1 hidden test file"));
    assert!(p.label(cx, "agents-changes-totals").is_none());
    p.click(cx, "diff-tests");
    assert_eq!(p.label(cx, "agents-changes-totals").as_deref(), Some("+2 −1 lines"));
    p.slot(cx, ChangesSlot::Ready { data: changes(ChangesState::Ready, vec![file("total.ts")]) });
    assert!(p.label(cx, "diff-tests").is_none());
    assert_eq!(p.scope(cx), DiffScope::Session);
}

#[gpui_kit::test]
fn dev_ins_181_un_depot_appele_tests_reste_visible(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540.0, &["tests/", "dossier/tests/", "tests/total.rs"]);
    cx.update(|cx| DiffView::global(cx).update(cx, |v, cx| v.change(|prefs| prefs.hide_tests = true, cx)));
    p.settle(cx);
    p.tab.read_with(cx, |tab, _| {
        assert_eq!(tab.listed.hidden_tests, 1);
        assert_eq!(tab.listed.files.len(), 2);
        assert!(tab.listed.files.iter().all(|f| f.repository));
    });
    p.slot(cx, ChangesSlot::Ready { data: changes(ChangesState::Ready, vec![file("tests/")]) });
    assert!(p.label(cx, "diff-tests").is_none());
}

#[gpui_kit::test]
fn dev_ins_181_petit_panneau_garde_le_menu_et_le_filtre(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 400.0, &["src/app.rs", "src/tests/app.rs"]);
    p.click(cx, "diff-more");
    p.pick(cx, "top", "Hide test files");
    p.frame(cx, |w, _| {
        let filter = w.find("diff-tests");
        assert_eq!(filter.label(), Some("Show 1 hidden test file"));
        assert!(filter.visible());
        assert!(filter.bounds().right() <= w.find("diff-more").bounds().left());
        assert!(w.find("diff-more").bounds().right() <= px(392.0));
    });
    p.click(cx, "diff-tests");
    assert_eq!(p.label(cx, "diff-tests").as_deref(), Some("Hide test files"));
}

#[gpui_kit::test]
fn reglages_dans_la_barre_puis_dans_le_menu(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540.0, &["a.rs"]);
    let prefs = |cx: &mut TestAppContext| p.tab.read_with(cx, |t, cx| t.view.read(cx).prefs().clone());
    p.click(cx, ("diff-layout", 1usize));
    p.click(cx, "diff-wrap");
    p.click(cx, "diff-spaces");
    p.click(cx, "diff-tree-toggle");
    assert_eq!(prefs(cx), DiffPrefs { split: true, wrap: false, ignore_spaces: false, tree: true, ..DiffPrefs::default() });
    p.frame(cx, |w, _| assert!(w.find("agents-changes-tree").visible()));
    p.click(cx, "diff-more");
    assert!(!p.labels(cx, "top").iter().any(|(l, _)| l == "Wrap lines"), "déjà dans la barre");
    p.pick(cx, "top", "Hide test files");
    assert!(prefs(cx).hide_tests);

    let narrow = Panel::ready(cx, 400.0, &["a.rs"]);
    narrow.frame(cx, |w, _| {
        assert!(w.try_find("diff-wrap").is_none() && w.try_find("diff-spaces").is_none() && w.try_find("diff-layouts").is_none());
        assert!(w.find("diff-more").bounds().right() <= px(392.0));
    });
    narrow.click(cx, "diff-more");
    let first: Vec<String> = narrow.labels(cx, "top").into_iter().take(3).map(|(l, _)| l).collect();
    assert_eq!(first, ["Side by side", "Wrap lines", "Ignore whitespace"]);
    let before = prefs(cx).wrap;
    narrow.pick(cx, "top", "Wrap lines");
    let after = narrow.tab.read_with(cx, |t, cx| t.view.read(cx).prefs().wrap);
    assert_eq!(after, !before);
}

#[gpui_kit::test]
fn dev_ins_205_changements_de_branche_jusqu_au_dossier(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 410.0, &["a.rs"]);
    p.click(cx, "diff-scope");
    p.pick(cx, "top", "Changes vs main");
    p.pick(cx, "sub", "main");
    assert_eq!(p.held.calls.borrow()[0].0, Scope::BranchFolder { reference: "refs/heads/main".into() });
    assert_eq!(p.label(cx, "diff-scope").as_deref(), Some("Diff scope: Changes vs main"));
    let file = ComparedFile {
        path: "sillon.txt".into(), status: ChangeStatus::Untracked, ..added(Part::Untracked, 1, &["SEIGLE"])
    };
    p.held.answer(0, vec![file]);
    p.settle(cx);
    assert_eq!(p.label(cx, "agents-changes-totals").as_deref(), Some("+1 −0 lines"));
    let bounds = p.tab.read_with(cx, |t, cx| bounds_text(t.compare.read(cx).diff_of(ID), None, None));
    assert!(bounds.contains("common ancestor with main") && bounds.contains("→ working tree") && bounds.contains("untracked"), "{bounds}");
    p.click(cx, "diff-branch");
    p.pick(cx, "top", "feature/facture");
    assert_eq!(p.held.calls.borrow()[1].0, Scope::BranchFolder { reference: "refs/heads/feature/facture".into() });
}

#[gpui_kit::test]
fn dev_ins_205_commit_seul_et_recherche_par_sujet(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 410.0, &["a.rs"]);
    p.click(cx, "diff-scope");
    p.pick(cx, "top", "Single commit");
    p.pick(cx, "sub", "Other commit…");
    p.frame(cx, |w, cx| w.input("totaux", cx));
    p.press_ref(cx, "enter");
    assert_eq!(p.comparisons(), 0, "le sujet n'est pas un identifiant");
    p.frame(cx, |w, _| assert_eq!(w.find("diff-ref-go").disabled(), Some(true)));
    p.press_ref(cx, "down");
    p.press_ref(cx, "enter");
    assert_eq!(p.held.calls.borrow()[0].0, Scope::SingleCommit { id: "abcdef0123456789".into() });
    assert_eq!(p.label(cx, "diff-scope").as_deref(), Some("Diff scope: Single commit abcdef0123"));
    p.held.answer(0, vec![added(Part::Commits, 1, &["SEIGLE"])]);
    p.settle(cx);
    let bounds = p.tab.read_with(cx, |t, cx| bounds_text(t.compare.read(cx).diff_of(ID), None, None));
    assert!(bounds.contains("first parent") && bounds.contains("→ abcdef0123"), "{bounds}");
}

#[gpui_kit::test]
fn dev_ins_205_les_quatre_entrees_en_francais(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let p = Panel::ready(cx, 410.0, &["a.rs"]);
        p.click(cx, "diff-scope");
        let labels = p.labels(cx, "top");
        for label in ["Changements vs main", "Historique vs main", "Commit seul", "Depuis un commit"] {
            assert!(labels.contains(&(label.to_string(), true)), "{label}");
        }
        p.pick(cx, "top", "Changements vs main");
        p.pick(cx, "sub", "Autre branche…");
        assert_eq!(p.label(cx, "diff-ref").as_deref(), Some("Branche à comparer au dossier actuel"));
        p.frame(cx, |w, cx| w.input("facture", cx));
        p.press_ref(cx, "down");
        p.press_ref(cx, "enter");
        assert_eq!(p.scope(cx), DiffScope::BranchFolder("refs/heads/feature/facture".into()));
        assert_eq!(p.label(cx, "diff-scope").as_deref(), Some("Portée du diff : Changements vs feature/facture"));
    });
}

#[gpui_kit::test]
fn dev_ins_205_portee_incomplete_sans_fichier_et_hors_releve(cx: &mut TestAppContext) {
    use inser_agents::review::files::compare::ScopeView;
    let p = Panel::ready(cx, 360., &["prix.py"]);
    let scope = DiffScope::BranchFolder("main".into());
    let state = ScopeState::Ready(ScopeView {
        checkout: None, repo: "/w/depot".into(), scope: scope.clone(), private: false, turn: None,
        base: Bound { label: "main".into(), oid: Some(BASE.into()), ancestor_of: Some(BASE.into()) },
        head: Bound { label: "working tree".into(), oid: None, ancestor_of: None },
        files: vec![], files_omitted: 1, local: LocalSummary::default(), worktree_stamp: Some(5),
    });
    cx.update(|cx| DiffCompare::global(cx).update(cx, |d, cx| {
        d.tasks.insert(ID.into(), TaskDiff { scope, state });
        cx.notify();
    }));
    p.settle(cx);
    assert_eq!(p.label(cx, "agents-ctx-message").as_deref(), Some("No changes to show in this partial comparison."));
    assert_eq!(p.label(cx, "agents-changes-omitted").as_deref(), Some("1 file could not be compared."));
}

/// Le menu de portée : 160 px au moins, lignes de 28, dans l'ordre ; le même bouton le referme ;
/// « Historique » se compare à une branche, « Depuis » garde le commit de départ.
#[gpui_kit::test]
fn le_menu_de_portee(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540.0, &["a.rs"]);
    cx.update(|cx| {
        ReviewActions::global(cx).update(cx, |a, cx| {
            a.slots.entry(ID.into()).or_default().checkpoints = Some(vec![1, 2]);
            cx.notify();
        });
    });
    p.click(cx, "diff-scope");
    let entries = p.labels(cx, "top");
    assert_eq!(
        entries.iter().map(|(l, _)| l.as_str()).collect::<Vec<_>>(),
        ["Session", "Changes vs main", "Uncommitted", "Latest turn", "Turn", "Single commit", "History vs main", "Since commit"]
    );
    p.frame(cx, |w, _| {
        let (menu, row, bar) = (w.find("menu").bounds(), w.find(SharedString::from("menu-top-0")).bounds(), w.find("diff-scope").bounds());
        assert!(menu.size.width >= px(160.0) && menu.size.width <= px(280.0), "{menu:?}");
        assert_eq!(row.size.height, px(28.0));
        assert_eq!((menu.left(), menu.top()), (bar.left(), bar.bottom() + px(4.0)));
    });
    // Un second clic sur le bouton referme, sans rouvrir.
    p.click(cx, "diff-scope");
    p.frame(cx, |w, _| assert!(w.try_find("menu").is_none()));

    p.click(cx, "diff-scope");
    p.pick(cx, "top", "History vs main");
    assert_eq!(p.labels(cx, "sub").iter().map(|(l, _)| l.as_str()).collect::<Vec<_>>(), ["main", "feature/facture", "Other branch…"]);
    p.pick(cx, "sub", "main");
    assert_eq!(p.scope(cx), DiffScope::Branch("refs/heads/main".into()));
    assert_eq!(p.held.calls.borrow()[0].0, Scope::Branch { reference: "refs/heads/main".into(), head: POINT.into() });
    // Pendant la comparaison : un squelette, pas l'ancienne liste.
    p.frame(cx, |w, _| {
        assert!(w.find("agents-changes-loading").visible() && w.find("agents-changes-reloading").visible());
        assert!(w.try_find("diff-file:a.rs").is_none());
        assert_eq!(w.find("diff-branch").label(), Some("Reference branch: main"));
    });
    p.held.answer(0, vec![ComparedFile {
        part: Part::Commits, status: ChangeStatus::Added, path: "neuf.rs".into(), old_path: None, binary: false, omitted: None, whole: None, repository: false,
        lines: vec![ComparedLine { old: None, new: Some(1), text: "a".into() }],
    }]);
    p.settle(cx);
    p.frame(cx, |w, _| {
        assert_eq!(w.find("diff-file:neuf.rs").label(), Some("neuf.rs, added, +1 −0"));
        // Les bornes et ce qu'elles excluent : dans l'infobulle, plus sur une ligne.
        assert!(w.try_find("diff-bounds").is_none());
    });
    let tip = p.tab.read_with(cx, |t, cx| bounds_text(t.compare.read(cx).diff_of(ID), None, None));
    assert_eq!(tip, "History vs main · main · 0000000aaa → HEAD · 1111111bbb");

    // Un commit : tout ce qui a changé depuis lui, et le bouton le dit.
    p.click(cx, "diff-scope");
    p.pick(cx, "top", "Since commit");
    p.pick(cx, "sub", "abcdef0 Arrondi des totaux");
    assert_eq!(p.scope(cx), DiffScope::Commit("abcdef0123456789".into()));
    assert_eq!(p.held.calls.borrow()[1].0, Scope::Commits { base: "abcdef0123456789".into(), head: POINT.into() });
    p.frame(cx, |w, _| {
        assert_eq!(w.find("diff-scope").label(), Some("Diff scope: Since commit abcdef0123"));
        assert!(w.try_find("diff-branch").is_none());
    });
    // Un commit absent des propositions se saisit ; Échap abandonne.
    p.click(cx, "diff-scope");
    p.pick(cx, "top", "Since commit");
    p.pick(cx, "sub", "Other commit…");
    p.frame(cx, |w, cx| {
        w.input("2222222c", cx);
        w.press("escape", cx);
        w.render_frame(cx);
        assert!(w.try_find("diff-ref").is_none());
    });
    p.click(cx, "diff-scope");
    p.pick(cx, "top", "Since commit");
    p.pick(cx, "sub", "Other commit…");
    p.frame(cx, |w, cx| {
        w.input("2222222c", cx);
        w.press("enter", cx);
    });
    p.settle(cx);
    assert_eq!(p.scope(cx), DiffScope::Commit("2222222c".into()));
    // Un tour choisi, au clavier : → ouvre les tours, le plus récent d'abord.
    p.click(cx, "diff-scope");
    p.frame(cx, |w, cx| {
        for key in ["home", "down", "down", "down", "down", "right", "down", "enter"] {
            w.press(key, cx);
        }
    });
    p.settle(cx);
    assert_eq!(p.scope(cx), DiffScope::Turn(1));
}

/// L'arbre : à droite, fermé au départ, lignes de 24 px, dossiers uniques réunis ; un clic déplie le
/// fichier dans la liste ; au clavier, → et ← ouvrent et remontent ; la largeur choisie se garde.
#[gpui_kit::test]
fn l_arbre_des_fichiers(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540.0, &["README.md", "src/lib/a.rs", "src/lib/b.rs"]);
    p.click(cx, "diff-tree-toggle");
    p.frame(cx, |w, _| {
        let tree = w.find("agents-changes-tree").bounds();
        assert_eq!((tree.size.width, tree.right()), (px(216.0), px(540.0)), "40 % de 540");
        let row = w.find(SharedString::from("agents-change-src/lib"));
        assert_eq!((row.label(), row.bounds().size.height), (Some("src/lib"), px(24.0)));
        assert!(w.try_find(SharedString::from("agents-change-src")).is_none(), "« src/lib » tient sur une ligne");
        // Le survol reste en retrait des bords.
        assert!(row.bounds().left() > tree.left() && row.bounds().right() < tree.right());
    });
    p.click(cx, SharedString::from("agents-change-src/lib/b.rs"));
    p.frame(cx, |w, _| assert!(w.find("diff-comment:src/lib/b.rs:R1").visible()));
    p.frame(cx, |w, cx| {
        w.press("left", cx);
        w.press("left", cx);
        w.render_frame(cx);
        assert!(w.try_find(SharedString::from("agents-change-src/lib/b.rs")).is_none(), "← remonte au dossier, puis le replie");
    });
    // Au clavier sur la poignée : 16 px de plus.
    p.frame(cx, |w, cx| {
        let at = w.find("diff-tree-resize").bounds().center();
        w.drag(at, at - gpui_kit::point(px(40.0), px(0.0)), cx);
    });
    p.settle(cx);
    let width = p.tab.read_with(cx, |t, cx| t.view.read(cx).prefs().tree_width);
    assert_eq!(width, Some(256.0));
}

/// Le Kernel montre le commit du dépôt, Bash le signale par une barre finale. Même feuille dans
/// l'arbre, même en-tête, ni faux ajout, ni ligne à commenter, même à la largeur minimale du panneau.
#[gpui_kit::test]
fn un_depot_imbrique_a_le_meme_nom_dans_la_liste_et_l_arbre(cx: &mut TestAppContext) {
    let path = "lib/dépôt à part";
    let point = DiffLine { kind: DiffKind::Add, a: None, b: Some(1), text: format!("Subproject commit {POINT}") };
    let p = Panel::ready(cx, 360.0, &["initial.rs"]);
    p.click(cx, "diff-tree-toggle");
    for (name, lines) in [(path.to_string(), vec![point]), (format!("{path}/"), vec![])] {
        let nested = FileChange { old_path: None, path: name, status: FileStatus::A, add: lines.len() as u32, del: 0, binary: false, lines };
        let data = changes(ChangesState::Ready, vec![nested]);
        p.slot(cx, ChangesSlot::Ready { data });
        p.frame(cx, |w, _| {
            assert_eq!(w.find("agents-changes-totals").label(), Some("+0 −0 lines"));
            assert_eq!(w.find("agents-change-lib/dépôt à part").label(), Some("lib/dépôt à part, Git repository"));
            assert!(w.try_find("agents-change-lib/dépôt à part/").is_none());
            assert_eq!(w.find("diff-file:lib/dépôt à part").label(), Some("lib/dépôt à part, added, Git repository"));
            assert_eq!(w.find("diff-file-copy:lib/dépôt à part").label(), Some("Copy path: lib/dépôt à part"));
        });
        p.click(cx, "agents-change-lib/dépôt à part");
        p.frame(cx, |w, _| {
            assert_eq!(w.find("diff-detail:lib/dépôt à part").label(), Some("Git repository. Its files aren’t shown here."));
            assert!(w.try_find("diff-comment:lib/dépôt à part:R1").is_none());
        });
    }
}

/// Un fichier non lu a pu changer. Un relevé vide et incomplet ne prouve donc rien sur lui.
#[gpui_kit::test]
fn dev_ins_191_releve_partiel_sans_fichier_affiche(cx: &mut TestAppContext) {
    use inser_agents::review::files::compare::ScopeView;

    let p = Panel::ready(cx, 360., &["prix.py"]);
    let show = |cx: &mut TestAppContext, omitted| {
        let scope = DiffScope::Turn(2);
        let bound = |label: &str| Bound { label: label.into(), oid: None, ancestor_of: None };
        let state = ScopeState::Ready(ScopeView {
            checkout: None, scope: scope.clone(), repo: "/w/depot".into(), base: bound("start"), head: bound("end"), turn: Some(2), private: true,
            files: vec![], files_omitted: omitted, local: LocalSummary::default(), worktree_stamp: None,
        });
        cx.update(|cx| DiffCompare::global(cx).update(cx, |d, cx| {
            d.tasks.insert(ID.into(), TaskDiff { scope, state });
            cx.notify();
        }));
        p.settle(cx);
    };
    show(cx, 1);
    assert_eq!(p.label(cx, "agents-ctx-message").as_deref(), Some("No changes to show in this partial comparison."));
    assert_eq!(p.label(cx, "agents-changes-omitted").as_deref(), Some("1 file could not be compared."));
    with_language(Language::French, || {
        show(cx, 2);
        assert_eq!(p.label(cx, "agents-ctx-message").as_deref(), Some("Aucun changement à afficher dans ce relevé partiel."));
        assert_eq!(p.label(cx, "agents-changes-omitted").as_deref(), Some("2 fichiers non comparés."));
    });
    show(cx, 0);
    assert_eq!(p.label(cx, "agents-ctx-message").as_deref(), Some("No net changes in this selection."));
    assert_eq!(p.label(cx, "agents-changes-omitted"), None);
}

#[gpui_kit::test]
fn dev_ins_265_choix_explicite_et_lisible_en_petit_panneau(cx: &mut TestAppContext) {
    struct Prompt {
        retain: bool,
        answer: Rc<std::cell::Cell<Option<bool>>>,
    }
    impl Render for Prompt {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let answer = self.answer.clone();
            div().size_full().flex().flex_col().child(ChangesTab::retention_card(
                17, self.retain, move |value, _, _| answer.set(Some(value)), cx,
            ))
        }
    }
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
    });
    for (lang, retained, duration, concurrent, forget) in [
        (Language::French, "Conserver 24 h", "24 h", "simultanées", "Oublier"),
        (Language::English, "Save for 24 h", "24 hours", "concurrent", "Forget"),
    ] {
        with_language(lang, || {
            for retain in [true, false] {
                let answer = Rc::new(std::cell::Cell::new(None));
                let window = cx.update(|cx| {
                    let options = WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(250.), px(230.)) })),
                        ..Default::default()
                    };
                    cx.open_window(options, |_, cx| cx.new(|_| Prompt { retain, answer: answer.clone() })).unwrap()
                });
                cx.update_window(window.into(), |_, w, cx| {
                    w.render_frame(cx);
                    let question = w.find("diff-retention").label().unwrap().to_string();
                    assert!(question.contains("17"));
                    if retain {
                        assert!(question.contains(duration) && question.contains(concurrent));
                    }
                    let yes = w.find("diff-retention-confirm");
                    assert_eq!(yes.label(), Some(if retain { retained } else { forget }));
                    for id in ["diff-retention-confirm", "diff-retention-cancel"] {
                        let button = w.find(id);
                        assert!(button.visible() && button.bounds().right() <= px(250.) && button.bounds().bottom() <= px(230.));
                    }
                    assert_eq!(answer.get(), None);
                    w.click("diff-retention-cancel", cx);
                    assert_eq!(answer.get(), Some(false));
                    w.click("diff-retention-confirm", cx);
                    assert_eq!(answer.get(), Some(true));
                }).unwrap();
            }
        });
    }
}

#[gpui_kit::test]
fn dev_ins_265_sans_annonce_de_conservation_le_menu_explique_la_limite(cx: &mut TestAppContext) {
    let panel = Panel::ready(cx, 300., &["prix.py"]);
    panel.store.update(cx, |s, cx| {
        s.bash = true;
        cx.notify();
    });
    cx.update(|cx| DiffCompare::global(cx).update(cx, |d, cx| {
        d.tasks.insert(ID.into(), TaskDiff {
            scope: DiffScope::LastTurn, state: ScopeState::Unavailable("No turn".into()),
        });
        cx.notify();
    }));
    panel.click(cx, "diff-more");
    let labels = panel.labels(cx, "top");
    assert!(labels.contains(&("Save this measurement…".into(), false)), "{labels:?}");
    assert!(!labels.iter().any(|(label, _)| label == "Forget this measurement…"));
}

/// La dernière lecture de Session ne renseigne ni sur le contenu ni sur la disponibilité d'un tour.
#[gpui_kit::test]
fn dev_ins_195_coupure_sur_un_releve_bash(cx: &mut TestAppContext) {
    use inser_agents::review::code_lines::DiffFile;
    use inser_agents::review::files::compare::ScopeView;

    let p = Panel::ready(cx, 360., &["session.py"]);
    p.store.update(cx, |s, cx| {
        s.bash = true;
        s.link = HarnessLink::Lost { reason: "coupure".into(), attempts: None };
        s.connected = false;
        cx.notify();
    });
    for scope in [DiffScope::LastTurn, DiffScope::Turn(3)] {
        let bound = |label: &str| Bound { label: label.into(), oid: None, ancestor_of: None };
        let state = ScopeState::Ready(ScopeView {
            checkout: None, scope: scope.clone(), repo: "/w/depot".into(), base: bound("start"), head: bound("end"), turn: Some(3), private: true,
            files: vec![DiffFile::from_harness(&file("lignes-achat.txt"))], files_omitted: usize::from(scope != DiffScope::LastTurn),
            local: LocalSummary::default(), worktree_stamp: None,
        });
        cx.update(|cx| DiffCompare::global(cx).update(cx, |d, cx| {
            d.tasks.insert(ID.into(), TaskDiff { scope, state });
            cx.notify();
        }));
        p.settle(cx);
        assert_eq!(p.label(cx, "agents-ctx-message").as_deref(), Some("This turn’s comparison is unavailable offline."));
        with_language(Language::French, || {
            assert_eq!(p.label(cx, "agents-ctx-message").as_deref(), Some("Relevé de ce tour indisponible hors connexion."));
        });
        p.frame(cx, |w, _| {
            for id in ["agents-changes-offline", "agents-changes-omitted", "agents-changes-totals", "diff-file:session.py", "diff-file:lignes-achat.txt"] {
                assert!(w.try_find(id).is_none(), "{id}");
            }
        });
    }
    p.choose(cx, DiffScope::Session);
    assert_eq!(p.label(cx, "agents-changes-offline").as_deref(), Some("Offline · showing the last successful refresh"));
    p.frame(cx, |w, _| assert!(w.find("diff-file:session.py").visible()));
}

#[gpui_kit::test]
fn dev_ins_195_reconnexion_sans_releve_du_tour(cx: &mut TestAppContext) {
    use inser_agents::review::files::compare::ScopeView;

    let p = Panel::ready(cx, 360., &["session.py"]);
    p.store.update(cx, |s, cx| {
        s.bash = true;
        s.connected = true;
        cx.notify();
    });
    let scope = DiffScope::LastTurn;
    let bound = |label: &str| Bound { label: label.into(), oid: None, ancestor_of: None };
    let state = ScopeState::Ready(ScopeView {
        checkout: None, scope: scope.clone(), repo: "/w/depot".into(), base: bound("start"), head: bound("end"), turn: Some(3), private: true,
        files: vec![], files_omitted: 0, local: LocalSummary::default(), worktree_stamp: None,
    });
    cx.update(|cx| DiffCompare::global(cx).update(cx, |d, cx| {
        d.tasks.insert(ID.into(), TaskDiff { scope, state });
        cx.notify();
    }));
    p.settle(cx);
    assert_eq!(p.label(cx, "agents-ctx-message").as_deref(), Some("This turn’s comparison is unavailable. Reload changes."));
    p.frame(cx, |w, _| assert!(w.find("agents-changes-refresh").visible()));
}

/// Vide, en lecture, en échec, hors connexion, trop gros, sans historique, tests masqués, portée
/// indisponible : un message lisible pour chacun.
#[gpui_kit::test]
fn un_message_lisible_pour_chaque_etat(cx: &mut TestAppContext) {
    let p = Panel::new(cx, 540.0, None);
    let says = |cx: &mut TestAppContext, id: &'static str| p.frame(cx, |w, _| w.try_find(id).and_then(|e| e.label().map(str::to_string)));
    let ready = |files: &[&str]| changes(ChangesState::Ready, files.iter().map(|f| file(f)).collect());
    p.slot(cx, ChangesSlot::Loading { data: None });
    assert_eq!(says(cx, "agents-changes-loading").as_deref(), Some("Loading changes…"));
    p.slot(cx, ChangesSlot::Ready { data: ready(&[]) });
    assert_eq!(says(cx, "agents-ctx-message").as_deref(), Some("No net changes in this selection."));
    p.frame(cx, |w, _| {
        // Rien à replier, compter ni situer ; la présentation et les actions restent.
        for id in ["diff-toggle-all", "agents-changes-totals", "diff-tree-toggle"] {
            assert!(w.try_find(id).is_none(), "{id}");
        }
        assert!(w.find("diff-wrap").visible() && w.find("diff-more").visible());
    });
    p.slot(cx, ChangesSlot::Ready { data: Changes { base: String::new(), ..ready(&[]) } });
    assert_eq!(says(cx, "agents-ctx-message").as_deref(), Some("No Git history to compare with."));
    p.slot(cx, ChangesSlot::Ready { data: Changes { truncated: true, ..ready(&["a.rs"]) } });
    assert_eq!(says(cx, "agents-changes-truncated").as_deref(), Some("Partial preview. The harness could not list every change."));
    // Une relecture refusée garde la dernière liste, dit pourquoi et se retente.
    p.slot(cx, ChangesSlot::Error { error: "délai dépassé".into(), data: Some(ready(&["a.rs"])) });
    p.frame(cx, |w, _| assert!(w.find("agents-changes-retry").visible() && w.find("diff-file:a.rs").visible()));
    p.slot(cx, ChangesSlot::Ready { data: ready(&["tests/a.rs"]) });
    cx.update(|cx| DiffView::global(cx).update(cx, |v, cx| v.change(|p| p.hide_tests = true, cx)));
    p.settle(cx);
    assert_eq!(says(cx, "agents-ctx-message").as_deref(), Some("Only test files changed. They are hidden (1)."));
    cx.update(|cx| DiffView::global(cx).update(cx, |v, cx| v.change(|p| p.hide_tests = false, cx)));
    // Hors connexion : la dernière lecture reste, et le dit ; sans elle, un message.
    let lost = |cx: &mut TestAppContext| {
        p.store.update(cx, |s, cx| {
            s.link = HarnessLink::Lost { reason: "coupure".into(), attempts: None };
            cx.notify();
        });
        p.settle(cx);
    };
    lost(cx);
    assert_eq!(says(cx, "agents-changes-offline").as_deref(), Some("Offline · showing the last successful refresh"));
    p.frame(cx, |w, _| assert!(w.try_find("agents-changes-refresh").is_none()));
    p.slot(cx, ChangesSlot::Ready { data: ready(&[]) });
    assert_eq!(says(cx, "agents-ctx-message").as_deref(), Some("Changes are unavailable offline."));
    p.store.update(cx, |s, cx| {
        s.link = HarnessLink::Ready;
        cx.notify();
    });
    // Une portée sans accès Git : le motif en bandeau, là où étaient les bornes.
    cx.update(|cx| DiffCompare::global(cx).update(cx, |d, cx| {
        d.set_source(None, cx);
        d.choose(ID, DiffScope::Local, cx).detach();
    }));
    p.settle(cx);
    assert_eq!(says(cx, "diff-bounds").as_deref(), Some("Uncommitted unavailable: Git comparison is unavailable for this session folder."));
    with_language(Language::French, || {
        assert_eq!(says(cx, "agents-ctx-message").as_deref(), Some("Recharge les changements ou choisis une autre portée."));
    });
}

#[gpui_kit::test]
fn dev_ins_197_un_echec_de_comparaison_ne_conclut_pas_a_un_diff_vide(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 360., &["sillon.txt"]);
    for scope in [DiffScope::LastTurn, DiffScope::Local, DiffScope::Branch("main".into())] {
        let state = ScopeState::Error { error: "Revision not found".into(), previous: None };
        cx.update(|cx| DiffCompare::global(cx).update(cx, |d, cx| {
            d.tasks.insert(ID.into(), TaskDiff { scope, state });
            cx.notify();
        }));
        p.settle(cx);
        assert!(p.label(cx, "diff-bounds").unwrap().contains("Revision not found"));
        assert_eq!(p.label(cx, "agents-ctx-message").as_deref(), Some("Reload changes or choose another scope."));
        p.frame(cx, |w, _| {
            assert!(w.find("agents-changes-refresh").visible());
            assert!(w.try_find("agents-changes-totals").is_none());
            assert!(w.try_find("diff-file:sillon.txt").is_none());
        });
    }
}

/// Un diff de session vide alors que la branche a des commits : le panneau dit où est le travail et y
/// mène. La phrase dépend de la réponse, pas du harness : partie du dernier commit, elle ne montre que
/// le non commité ; partie de plus loin, elle ne le dit pas. Une autre portée vide ne propose rien.
#[gpui_kit::test]
fn un_diff_vide_mene_aux_commits_de_la_branche(cx: &mut TestAppContext) {
    use inser_agents::harness::core::{HarnessKind, Launched};
    const HEAD: &str = "abcdef0123456789";
    let slot = |base: &str| ChangesSlot::Ready { data: Changes { base: base.into(), checkpoint: None, ..changes(ChangesState::Ready, vec![]) } };
    let p = Panel::new(cx, 540.0, Some(slot(BASE)));
    let says = |cx: &mut TestAppContext, id: &'static str| p.frame(cx, |w, _| w.try_find(id).and_then(|e| e.label().map(str::to_string)));
    let commits = "This branch has 2 commits since main.";
    let from_head = "This scope starts at the last commit: it only shows what is not committed yet. This branch has 2 commits since main.";
    for bash in [false, true] {
        p.store.update(cx, |s, cx| {
            s.bash = bash;
            s.harness_launch = bash.then_some(Launched { kind: HarnessKind::Bash, version: None, bash: true, notice: None });
            cx.notify();
        });
        p.slot(cx, slot(BASE));
        assert_eq!(says(cx, "agents-ctx-message").as_deref(), Some("No net changes in this selection."));
        assert_eq!(says(cx, "agents-changes-ahead").as_deref(), Some(commits), "bash : {bash}");
        p.slot(cx, slot(HEAD));
        assert_eq!(says(cx, "agents-changes-ahead").as_deref(), Some(from_head), "bash : {bash}");
    }
    // Le harness n'a pas su isoler la session : la même issue est proposée.
    let ChangesSlot::Ready { data } = slot(HEAD) else { unreachable!() };
    p.slot(cx, ChangesSlot::Ready { data: Changes { truncated: true, ..data } });
    assert_eq!(says(cx, "agents-ctx-message").as_deref(), Some("No files in this preview."));
    with_language(Language::French, || {
        assert_eq!(
            says(cx, "agents-changes-ahead").as_deref(),
            Some("Cette portée part du dernier commit : elle ne montre que ce qui n'est pas encore commité. Cette branche a 2 commits depuis main.")
        );
        assert_eq!(says(cx, "agents-changes-versus").as_deref(), Some("Historique vs main"));
    });
    p.click(cx, "agents-changes-versus");
    assert_eq!(p.scope(cx), DiffScope::Branch("refs/heads/main".into()));
    assert_eq!(p.held.calls.borrow()[0].0, Scope::Branch { reference: "refs/heads/main".into(), head: "HEAD".into() });
    p.held.answer(0, vec![]);
    p.settle(cx);
    assert_eq!(says(cx, "agents-ctx-message").as_deref(), Some("No net changes in this selection."));
    assert_eq!(says(cx, "agents-changes-versus"), None);
}

/// Le menu « … » porte toutes les actions, avec le motif de celles qui ne sont pas possibles ; la
/// confirmation prend le focus et le rend ; « Annuler la restauration » reste à portée.
#[gpui_kit::test]
fn toutes_les_actions_dans_le_menu(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540.0, &["a.rs"]);
    let flag = |name: &str, on| FlagView {
        name: name.into(), summary: String::new(), stage: FlagStage::Experimental, source: FlagSource::Default, next: on, on, settable: true,
    };
    let set = |rebase: bool, cx: &mut TestAppContext| {
        p.store.update(cx, |s, cx| {
            s.flags.flags = Some(vec![flag("changes.publish", false), flag("changes.rebase", rebase)]);
            cx.notify();
        });
        cx.update(|cx| {
            ReviewActions::global(cx).update(cx, |a, cx| {
                let slot = a.slots.entry(ID.into()).or_default();
                (slot.workspace, slot.checkpoints) = (Some(Workspace::Worktree), Some(vec![1, 2]));
                cx.notify();
            })
        });
        p.settle(cx);
    };
    set(true, cx);
    p.click(cx, "diff-more");
    let on = |label: &str, enabled| (label.to_string(), enabled);
    assert_eq!(p.labels(cx, "top"), [
        on("Apply to project…", true), on("Publish…", true), on("Rebase…", true), on("Restore to", true), on("Fork from", true), on("Hide test files", true),
        on("Find in changes", true),
    ]);
    p.pick(cx, "top", "Restore to");
    assert_eq!(p.labels(cx, "sub").iter().map(|(l, _)| l.as_str()).collect::<Vec<_>>(), ["Turn 2", "Turn 1", "Start"]);
    p.pick(cx, "top", "Fork from");
    assert_eq!(p.labels(cx, "sub").iter().map(|(l, _)| l.as_str()).collect::<Vec<_>>(), ["Turn 2", "Turn 1", "Start"]);
    p.pick(cx, "top", "Restore to");
    p.pick(cx, "sub", "Turn 1");
    p.frame(cx, |w, cx| {
        assert_eq!(w.find("review-cancel").focused(), Some(true), "une seconde Entrée n'écrit rien");
        w.press("enter", cx);
        w.render_frame(cx);
        assert!(w.try_find("review-do").is_none());
        assert!(p.tab.read(cx).more_focus.is_focused(w), "le focus revient au bouton du menu");
    });
    assert!(p.mock.calls_to("harness_restore_checkpoint").is_empty());
    // Un drapeau éteint : l'action reste visible, dit pourquoi, et mène au réglage.
    set(false, cx);
    p.click(cx, "diff-more");
    let entries = p.labels(cx, "top");
    assert!(entries.contains(&on("Rebase…", false)) && entries.contains(&on("Flags…", true)), "{entries:?}");
    assert!(entries.contains(&on("Publish…", true)), "l'ancien drapeau de publication ne compte plus");
    p.pick(cx, "top", "Flags…");
    p.store.read_with(cx, |s, _| {
        use inser_agents::settings::pages::{NamedPage, SettingsPage};
        assert_eq!(s.settings_page, SettingsPage::Named(NamedPage::Flags));
    });
    // Pendant un tour, rien ne s'applique ; après une restauration, son annulation est proposée.
    p.store.update(cx, |s, cx| {
        s.tasks.get_mut(ID).unwrap().state = TaskState::Running;
        cx.notify();
    });
    p.settle(cx);
    p.click(cx, "diff-more");
    let entries = p.labels(cx, "top");
    for label in ["Apply to project…", "Rebase…", "Restore to", "Fork from"] {
        assert!(entries.contains(&on(label, false)), "{label} : {entries:?}");
    }
    p.frame(cx, |w, cx| w.press("escape", cx));
    p.store.update(cx, |s, cx| {
        s.tasks.get_mut(ID).unwrap().state = TaskState::Idle;
        cx.notify();
    });
    cx.update(|cx| {
        ReviewActions::global(cx).update(cx, |a, cx| {
            let slot = a.slots.get_mut(ID).unwrap();
            (slot.notice, slot.undo) = (Some("Restored to turn 1.".into()), Some("sauvegarde".into()));
            cx.notify();
        })
    });
    p.settle(cx);
    p.frame(cx, |w, _| {
        assert_eq!(w.find("review-notice").label(), Some("Restored to turn 1."));
        assert_eq!(w.find("review-undo").label(), Some("Undo restore…"));
    });
}

/// « Publier… » ouvre la fenêtre de livraison, sous Kernel comme sous un Bash de cette machine ; ni
/// hors connexion, ni pour les dossiers d'un hôte distant. L'ancienne publication du Kernel n'est
/// jamais appelée.
#[gpui_kit::test]
fn publier_ouvre_la_fenetre_de_livraison(cx: &mut TestAppContext) {
    use inser_agents::harness::core::{HarnessKind, Launched};
    let p = Panel::ready(cx, 540.0, &["a.rs"]);
    let names = |p: &Panel, cx: &mut TestAppContext| -> Vec<String> {
        p.click(cx, "diff-more");
        p.labels(cx, "top").into_iter().map(|(l, _)| l).collect()
    };
    let open_then_close = |cx: &mut TestAppContext| {
        p.pick(cx, "top", "Publish…");
        p.store.update(cx, |s, cx| {
            assert_eq!(s.delivery, Some(ID.into()));
            s.close_delivery(cx);
        });
        p.settle(cx);
    };
    assert!(names(&p, cx).iter().any(|name| name == "Publish…"));
    open_then_close(cx);
    p.frame(cx, |w, _| assert!(w.try_find("review-do").is_none(), "pas l'ancienne confirmation"));
    // Bash lancé par inser sur cette machine : la seule action possible, les autres disent pourquoi.
    p.store.update(cx, |s, cx| {
        s.bash = true;
        s.harness_launch = Some(Launched { kind: HarnessKind::Bash, version: None, bash: true, notice: None });
        cx.notify();
    });
    p.settle(cx);
    assert_eq!(names(&p, cx), ["Apply to project…", "Publish…", "Rebase…", "Restore to", "Fork from", "Hide test files", "Find in changes"]);
    let possible: Vec<_> = p.labels(cx, "top").into_iter().filter(|(_, enabled)| *enabled).map(|(l, _)| l).collect();
    assert_eq!(possible, ["Publish…", "Hide test files", "Find in changes"]);
    open_then_close(cx);
    // Un Bash distant : ses dossiers ne sont pas ici.
    if !cfg!(target_os = "linux") {
        p.store.update(cx, |s, cx| {
            s.harness_launch = None;
            cx.notify();
        });
        p.settle(cx);
        assert_eq!(names(&p, cx), ["Apply to project…", "Rebase…", "Restore to", "Fork from", "Hide test files", "Find in changes"]);
        p.click(cx, "diff-more");
    }
    p.store.update(cx, |s, cx| {
        s.bash = false;
        s.link = HarnessLink::Lost { reason: "coupure".into(), attempts: None };
        cx.notify();
    });
    p.settle(cx);
    assert!(!names(&p, cx).iter().any(|name| name == "Publish…"));
    assert!(p.mock.calls_to("harness_publish_changes").is_empty());
}

#[gpui_kit::test]
fn dev_ins_226_le_meme_fichier_dans_un_tour_et_dans_la_session(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540., &["a.rs"]);
    journal(&p.mock);
    p.choose(cx, DiffScope::Turn(2));
    p.held.answer(0, vec![added(Part::Commits, 73, &["taux = 0.80"])]);
    p.settle(cx);
    p.store.update(cx, |s, cx| s.show_changes(ID, None, cx));
    p.settle(cx);
    assert_eq!(p.scope(cx), DiffScope::Turn(2), "une ouverture ordinaire garde la portée");
    for pass in 0..2 {
        p.store.update(cx, |s, cx| s.show_changes(ID, Some("a.rs".into()), cx));
        p.settle(cx);
        assert_eq!(p.scope(cx), DiffScope::Session, "le fichier demandé vient du bilan de session");
        p.frame(cx, |w, _| {
            assert!(w.find("diff-comment:a.rs:R1").visible());
            assert!(w.try_find("diff-comment:a.rs:R73").is_none());
        });
        if pass == 0 {
            p.click(cx, "diff-file:a.rs");
            p.frame(cx, |w, _| assert!(w.try_find("diff-comment:a.rs:R1").is_none()));
        }
    }
}

#[gpui_kit::test]
fn dev_ins_226_reponse_retardee_et_remontage_du_panneau(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540., &["a.rs"]);
    p.choose(cx, DiffScope::Local);
    p.store.update(cx, |s, cx| s.show_session_changes(ID, Some("a.rs".into()), cx));
    p.held.answer(0, vec![added(Part::Unstaged, 73, &["ancien"])]);
    p.settle(cx);
    assert_eq!(p.scope(cx), DiffScope::Session);
    p.frame(cx, |w, _| assert!(w.find("diff-comment:a.rs:R1").visible()));
    p.choose(cx, DiffScope::Local);
    p.held.answer(1, vec![added(Part::Unstaged, 73, &["actuel"])]);
    p.settle(cx);
    let _remounted = p.frame(cx, |w, cx| cx.new(|cx| ChangesTab::new(ID.into(), w, cx)));
    p.settle(cx);
    assert_eq!(p.scope(cx), DiffScope::Local, "aucun ancien clic ne doit prendre la place du choix");
}

/// Un fichier demandé par la carte du fil arrive déplié et en haut, même demandé avant l'ouverture.
#[gpui_kit::test]
fn le_fil_ouvre_un_fichier_deplie(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540.0, &["a.rs", "b.rs"]);
    p.store.update(cx, |s, cx| s.show_changes(ID, Some("b.rs".into()), cx));
    p.settle(cx);
    p.frame(cx, |w, _| {
        assert!(w.find("diff-comment:b.rs:R1").visible());
        assert!(w.try_find("diff-comment:a.rs:R1").is_none());
    });
    let late = Panel::new(cx, 540.0, None);
    late.store.update(cx, |s, cx| s.show_changes(ID, Some("c.rs".into()), cx));
    late.settle(cx);
    late.slot(cx, ChangesSlot::Ready { data: changes(ChangesState::Ready, vec![file("a.rs"), file("c.rs")]) });
    late.frame(cx, |w, _| assert!(w.find("diff-comment:c.rs:R1").visible()));
}

#[gpui_kit::test]
fn bash_diff_sans_checkpoint_ni_actions_git_et_dossier_distant(cx: &mut gpui_kit::TestAppContext) {
    use crate::session_panel::SessionPanelView;

    let payload = json!({
        "state": "ready", "repo": "/distant/.worktrees/bash-tache", "base": "", "truncated": false,
        "files": [{"path":"test.rs","status":"A","binary":false,"add":1,"del":0,
                   "lines":[{"kind":"+","a":null,"b":1,"text":"fn ajout() {}"}]}]
    });
    let data: Changes = serde_json::from_value(payload.clone()).unwrap();
    let mock = MockHarness::new(MockOptions::instant());
    mock.set_override("harness_changes", Some(Arc::new(move |_, _| {
        Box::pin(futures::future::ready(Ok(payload.clone())))
    })));
    let (diff, card) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        inser_agents_ui::init(cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link = HarnessLink::Ready;
            s.view = View::Sessions;
            s.panes = vec!["tache".into()];
            s.rpc_protocol = Some(4);
            s.bash = true;
            s.tasks.insert("tache".into(), serde_json::from_value(json!({
                "taskId":"tache","repo":"/distant/projet","engine":"claude-bash","instance":"claude-bash","state":"idle"
            })).unwrap());
            s.changes.insert("tache".into(), ChangesSlot::Ready { data });
            s
        });
        AgentsStore::set_global(cx, store);
        ReviewTabs::global(cx).update(cx, |tabs, _| {
            tabs.sets.insert("tache".into(), TabSet { open: vec![ReviewTab::Files, ReviewTab::Changes], active: 0 });
        });
        let options = || WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(340.0), px(490.0)) })),
            ..Default::default()
        };
        let (diff, _) = gpui_kit::open_window(options(), cx, |w, cx| cx.new(|cx| ContextPanel::new(w, cx))).unwrap();
        SessionPanel::global(cx).update(cx, |p, cx| p.set_inline("tache", true, cx));
        let (card, _) = gpui_kit::open_window(options(), cx, |w, cx| cx.new(|cx| SessionPanelView::new(w, cx))).unwrap();
        (diff, card)
    });
    cx.run_until_parked();
    cx.update_window(diff, |_, w, cx| {
        w.render_frame(cx);
        w.render_frame(cx);
        assert_eq!(ReviewTabs::global(cx).read(cx).tabs("tache").open, [ReviewTab::Changes]);
        assert!(w.try_find("agents-changes-read-only").is_none(), "le diff se commente : plus de cadenas");
        assert!(w.try_find("review-apply").is_none());
        // La remarque est possible ; les actions absentes de Bash le disent dans le menu.
        w.click("diff-file:test.rs", cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-comment:test.rs:R1").label(), Some("Comment on line 1 (after) of test.rs"));
        w.click("diff-more", cx);
        w.render_frame(cx);
        let entries: Vec<_> = (0..12).filter_map(|i| w.try_find(SharedString::from(format!("menu-top-{i}")))).filter_map(|e| e.label().map(str::to_string)).collect();
        assert_eq!(entries, ["Side by side", "Wrap lines", "Ignore whitespace", "Apply to project…", "Rebase…", "Restore to", "Fork from", "Hide test files", "Find in changes"]);
        assert!((4..8).all(|i| w.find(SharedString::from(format!("menu-top-{i}"))).disabled() == Some(true)));
    }).unwrap();
    cx.update_window(card, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("agents-sp-bash").is_none());
        assert!(w.try_find("agents-sp-folder").is_none());
        assert_eq!(w.find("agents-sp-changes").label(), Some("1 file"));
        crate::session_panel::show_section(inser_agents::review::panel::Section::Session, cx);
        w.render_frame(cx);
        assert_eq!(w.find("agents-sp-bash").label(), Some("Orcharness Bash"));
        assert_eq!(w.find("agents-sp-folder").label(), Some("/distant/.worktrees/bash-tache"));
        for id in ["agents-sp-editor", "agents-sp-branch", "agents-sp-publish"] {
            assert!(w.try_find(id).is_none());
        }
    }).unwrap();
    assert_eq!(mock.calls_to("harness_changes").len(), 1);
    for method in ["harness_journal", "harness_flags", "harness_list_dir", "harness_account", "harness_session_folder"] {
        assert!(mock.calls_to(method).is_empty(), "{method}");
    }
}

#[test]
fn les_parents_de_l_arbre_des_changements() {
    let row = |id: &str, depth, folder| ChangeRow { id: id.into(), name: id.into(), depth, folder };
    let rows = vec![row("src", 0, Some(true)), row("src/a", 1, Some(true)), row("src/a/x.rs", 2, None), row("src/b.rs", 1, None), row("c.rs", 0, None)];
    let nav = change_nav(&rows);
    let parents: Vec<Option<&str>> = nav.iter().map(|n| n.parent.as_deref()).collect();
    assert_eq!(parents, vec![None, Some("src"), Some("src/a"), Some("src"), None]);
    assert!(nav[0].has_children && nav[0].expanded && !nav[4].has_children);
    // ← sur un fichier remonte à son dossier.
    assert_eq!(tree_key(&nav, 3, TreeKey::Left), TreeMove::Focus(0));
}

#[test]
fn ecrans_des_changements() {
    assert_eq!(changes_screen(None, None, false), ChangesScreen::NoTask);
    assert_eq!(changes_screen(Some("t"), None, false), ChangesScreen::Loading);
    let err = ChangesSlot::Error { error: "refus".into(), data: None };
    assert_eq!(changes_screen(Some("t"), Some(&err), false), ChangesScreen::Error("refus".into()));
    let starting = ChangesSlot::Ready { data: changes(ChangesState::Ready, vec![]) };
    assert_eq!(changes_screen(Some("t"), Some(&starting), true), ChangesScreen::Preparing);
    let missing = ChangesSlot::Ready { data: changes(ChangesState::FolderMissing, vec![]) };
    assert_eq!(changes_screen(Some("t"), Some(&missing), false), ChangesScreen::FolderMissing("/w/depot".into()));
    assert_eq!(changes_screen(Some("t"), Some(&missing), true), ChangesScreen::FolderMissing("/w/depot".into()));
    let stale = ChangesSlot::Error { error: "refus".into(), data: Some(changes(ChangesState::Ready, vec![])) };
    assert_eq!(changes_screen(Some("t"), Some(&stale), true), ChangesScreen::Error("refus".into()));
    let retry = ChangesSlot::Loading { data: Some(changes(ChangesState::FolderMissing, vec![])) };
    assert_eq!(changes_screen(Some("t"), Some(&retry), false), ChangesScreen::Loading);
    let mut partial = changes(ChangesState::Ready, vec![]);
    partial.truncated = true;
    assert_eq!(changes_screen(Some("t"), Some(&ChangesSlot::Ready { data: partial }), true), ChangesScreen::Ready);
    let ready = ChangesSlot::Loading { data: Some(changes(ChangesState::Ready, vec![file("a.rs")])) };
    assert_eq!(changes_screen(Some("t"), Some(&ready), true), ChangesScreen::Ready);
}

#[test]
fn arbre_des_changements() {
    let files = vec![file("src/a.rs"), file("src/b.rs"), file("README.md"), file("crates/un/deux/c.rs")];
    let tree = file_tree(&files);
    let all = change_rows(&tree, &HashSet::new());
    let seen: Vec<(&str, &str, usize)> = all.iter().map(|r| (r.id.as_str(), r.name.as_str(), r.depth)).collect();
    // Dossiers d'abord ; une suite de dossiers uniques tient sur une ligne.
    assert_eq!(seen, [
        ("crates/un/deux", "crates/un/deux", 0), ("crates/un/deux/c.rs", "c.rs", 1),
        ("src", "src", 0), ("src/a.rs", "a.rs", 1), ("src/b.rs", "b.rs", 1), ("README.md", "README.md", 0),
    ]);
    let folded = change_rows(&tree, &HashSet::from(["src".to_string(), "crates/un/deux".to_string()]));
    assert_eq!(folded.iter().map(|r| r.folder).collect::<Vec<_>>(), [Some(false), Some(false), None]);
}

/// « a.rs » dans une comparaison : `text` ajouté à la ligne `at`.
fn added(part: Part, at: u32, texts: &[&str]) -> ComparedFile {
    let lines = texts.iter().zip(at..).map(|(text, n)| ComparedLine { old: None, new: Some(n), text: text.to_string() }).collect();
    ComparedFile { part, status: ChangeStatus::Modified, path: "a.rs".into(), old_path: None, binary: false, omitted: None, whole: None, repository: false, lines }
}

/// Un fichier coupé compte en entier dans le total ; un fichier jamais lu en fait un minimum, dit tel.
#[gpui_kit::test]
fn le_total_dit_ce_qu_il_n_a_pas_compte(cx: &mut TestAppContext) {
    let whole = Some(Whole { lines: 6_000, added: 6_000, removed: 0 });
    let long = ComparedFile { path: "long.txt".into(), omitted: Some(Omitted::FileLimit), whole, ..added(Part::Untracked, 1, &["x"]) };
    let huge = ComparedFile { path: "gros.txt".into(), omitted: Some(Omitted::TooLarge), ..added(Part::Untracked, 1, &[]) };
    let small = added(Part::Unstaged, 1, &["a", "b", "c", "d"]);
    for (files, total) in [
        (vec![small.clone(), long.clone()], "+6004 −0 lines"),
        (vec![small, long, huge], "At least +6004 −0 lines"),
    ] {
        let p = Panel::ready(cx, 400.0, &["a.rs"]);
        p.choose(cx, DiffScope::Local);
        p.held.answer(0, files);
        p.settle(cx);
        assert_eq!(p.label(cx, "agents-changes-totals").as_deref(), Some(total));
        // La barre la plus étroite garde ses boutons à leur place.
        p.frame(cx, |w, _| {
            let (total, more) = (w.find("agents-changes-totals").bounds(), w.find("diff-more").bounds());
            assert!(total.left() >= w.find("diff-scope").bounds().right() && more.right() <= px(400.0), "{total:?} {more:?}");
        });
    }
}

/// Les points de deux tours finis, pour « Dernier tour ».
fn journal(mock: &MockHarness) {
    mock.set_override("harness_journal", Some(Arc::new(|_, _| {
        Box::pin(async {
            Ok(json!([
                {"seq": 20, "tsMs": 0, "taskId": ID, "turn": 2, "kind": "checkpoint.created", "payload": {"commit": POINT}},
                {"seq": 10, "tsMs": 0, "taskId": ID, "turn": 1, "kind": "checkpoint.created", "payload": {"commit": BASE}},
            ]))
        })
    })));
}

/// À la fin d'un tour, la portée affichée se relit d'elle-même. L'ancien diff reste à l'écran jusqu'à la
/// réponse, le fichier reste déplié et la remarque en cours de saisie continue. Un tour choisi ne bouge pas.
#[gpui_kit::test]
fn la_portee_affichee_suit_la_fin_d_un_tour(cx: &mut TestAppContext) {
    const NEXT: &str = "2222222ccccccccccccccccccccccccccccccccc";
    let p = Panel::ready(cx, 540.0, &["a.rs"]);
    journal(&p.mock);
    let scopes = [
        (DiffScope::Local, Part::Unstaged, "diff-comment:unstaged:a.rs:R73", Some(Scope::Local)),
        (DiffScope::BranchFolder("main".into()), Part::Commits, "diff-comment:a.rs:R73", Some(Scope::BranchFolder { reference: "main".into() })),
        (DiffScope::SingleCommit(POINT.into()), Part::Commits, "diff-comment:a.rs:R73", Some(Scope::SingleCommit { id: POINT.into() })),
        (DiffScope::Branch("main".into()), Part::Commits, "diff-comment:a.rs:R73", Some(Scope::Branch { reference: "main".into(), head: NEXT.into() })),
        (DiffScope::Commit("abcdef0123456789".into()), Part::Commits, "diff-comment:a.rs:R73", Some(Scope::Commits { base: "abcdef0123456789".into(), head: NEXT.into() })),
        (DiffScope::LastTurn, Part::Commits, "diff-comment:a.rs:R73", Some(Scope::Commits { base: BASE.into(), head: POINT.into() })),
        (DiffScope::Turn(2), Part::Commits, "diff-comment:a.rs:R73", None),
    ];
    for (scope, part, line, again) in scopes {
        p.turn_ends(cx, POINT);
        p.choose(cx, scope.clone());
        let asked = p.comparisons();
        p.held.answer(asked - 1, vec![added(part, 73, &["* 180", "suite"])]);
        p.settle(cx);
        if p.frame(cx, |w, _| w.try_find(line).is_none()) {
            p.click(cx, "diff-toggle-all");
        }
        p.click(cx, line);
        p.frame(cx, |w, cx| w.input("Pourquoi ?", cx));
        p.settle(cx);

        p.turn_ends(cx, NEXT);
        assert_eq!(p.comparisons(), asked + usize::from(again.is_some()), "{scope:?}");
        assert_eq!(p.label(cx, "agents-changes-totals").as_deref(), Some("+2 −0 lines"), "l'ancien diff reste affiché");
        p.frame(cx, |w, _| {
            assert!(w.try_find("agents-changes-loading").is_none() && w.try_find("agents-changes-reloading").is_none() && w.try_find("diff-bounds").is_none());
            assert!(w.find("diff-note").visible());
        });
        if let Some(again) = again {
            assert_eq!(p.held.calls.borrow()[asked].0, again);
            // L'agent a remis la ligne et ajouté une autre au-dessus.
            p.held.answer(asked, vec![added(part, 72, &["neuve", "* 18", "suite"])]);
            p.settle(cx);
            assert_eq!(p.label(cx, "agents-changes-totals").as_deref(), Some("+3 −0 lines"));
            assert_eq!(p.label(cx, "diff-note").as_deref(), Some("Comment on line 73 (after) of a.rs"));
            assert!(p.label(cx, "diff-note-rewritten").is_some(), "la ligne n'est plus celle qu'on commentait");
        }
        p.click(cx, "diff-note-cancel");
        assert!(p.frame(cx, |w, _| w.try_find(line).is_some()), "{scope:?} : toujours déplié");
    }
    // Un tour qui échoue a pu écrire : le dossier se relit, sans attendre le diff de session.
    p.choose(cx, DiffScope::Local);
    let asked = p.comparisons();
    p.held.answer(asked - 1, vec![added(Part::Unstaged, 73, &["* 180"])]);
    for state in [TaskState::Running, TaskState::Failed] {
        p.store.update(cx, |s, cx| {
            s.tasks.get_mut(ID).unwrap().state = state;
            cx.notify();
        });
        p.settle(cx);
        assert_eq!(p.comparisons(), asked + usize::from(state == TaskState::Failed));
    }
    // Le diff de session n'a pas de portée à relire.
    p.choose(cx, DiffScope::Session);
    let asked = p.comparisons();
    p.turn_ends(cx, POINT);
    assert_eq!(p.comparisons(), asked);
}

/// Un onglet caché ne lit rien ; montré, il se rattrape d'une seule lecture. Hors connexion non plus.
#[gpui_kit::test]
fn un_onglet_cache_se_rattrape_quand_il_est_montre(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540.0, &["a.rs"]);
    p.choose(cx, DiffScope::Local);
    p.held.answer(0, vec![added(Part::Unstaged, 73, &["* 180"])]);
    p.settle(cx);
    let show = |on: bool, cx: &mut TestAppContext| {
        p.host.update(cx, |h, cx| {
            h.shown = on;
            cx.notify();
        });
        p.settle(cx);
    };
    show(false, cx);
    p.turn_ends(cx, POINT);
    p.turn_ends(cx, POINT);
    p.away_and_back(cx);
    assert_eq!(p.comparisons(), 1);
    show(true, cx);
    assert_eq!(p.comparisons(), 2);
    p.held.answer(1, vec![added(Part::Unstaged, 73, &["* 18", "suite"])]);
    p.settle(cx);
    assert_eq!(p.label(cx, "agents-changes-totals").as_deref(), Some("+2 −0 lines"));
    show(false, cx);
    show(true, cx);
    assert_eq!(p.comparisons(), 2, "rien n'a bougé entre-temps");
    // Hors connexion, la relecture attend le retour.
    let link = |link: HarnessLink, cx: &mut TestAppContext| {
        p.store.update(cx, |s, cx| {
            s.link = link;
            cx.notify();
        });
        p.settle(cx);
    };
    link(HarnessLink::Lost { reason: "interrompu".into(), attempts: None }, cx);
    p.away_and_back(cx);
    assert_eq!(p.comparisons(), 2);
    link(HarnessLink::Ready, cx);
    assert_eq!(p.comparisons(), 3);
}

/// La fenêtre revient au premier plan : ce qui dépend du dossier se relit, une fois. Un tour passé, non ;
/// ni le diff de session du Kernel, qui finit à un point ; celui de Bash, si. « Recharger » ne lit qu'une fois.
#[gpui_kit::test]
fn au_retour_de_la_fenetre_le_dossier_est_relu(cx: &mut TestAppContext) {
    use inser_agents::harness::core::{HarnessKind, Launched};
    let p = Panel::ready(cx, 540.0, &["a.rs"]);
    journal(&p.mock);
    let sessions = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (count, data) = (sessions.clone(), serde_json::to_value(changes(ChangesState::Ready, vec![file("a.rs")])).unwrap());
    p.mock.set_override("harness_changes", Some(Arc::new(move |_, _| {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let data = data.clone();
        Box::pin(async move { Ok(data) })
    })));
    let sessions = || sessions.load(std::sync::atomic::Ordering::SeqCst);
    p.away_and_back(cx);
    assert_eq!((p.comparisons(), sessions()), (0, 0), "le diff de session du Kernel ne dépend pas du dossier");
    for (scope, reads) in [(DiffScope::Local, 1), (DiffScope::Branch("main".into()), 1), (DiffScope::Commit("abcdef0123456789".into()), 1), (DiffScope::LastTurn, 0), (DiffScope::Turn(2), 0)] {
        p.choose(cx, scope.clone());
        let asked = p.comparisons();
        p.held.answer(asked - 1, vec![added(Part::Unstaged, 73, &["* 180"])]);
        p.settle(cx);
        // Trois allers-retours pendant une même lecture : une seule autre la suit.
        p.away_and_back(cx);
        assert_eq!(p.comparisons(), asked + reads, "{scope:?}");
        if reads > 0 {
            p.away_and_back(cx);
            p.away_and_back(cx);
            assert_eq!(p.comparisons(), asked + 1);
            p.held.answer(asked, vec![added(Part::Unstaged, 73, &["dépassé"])]);
            p.settle(cx);
            assert_eq!(p.comparisons(), asked + 2);
            p.held.answer(asked + 1, vec![added(Part::Unstaged, 73, &["* 18"])]);
            p.settle(cx);
            assert_eq!(p.comparisons(), asked + 2);
        }
    }
    assert_eq!(sessions(), 0);
    // « Recharger » relit le diff de session, puis la portée : une seule fois.
    p.choose(cx, DiffScope::Local);
    let asked = p.comparisons();
    p.held.answer(asked - 1, vec![added(Part::Unstaged, 73, &["* 180"])]);
    p.settle(cx);
    p.click(cx, "agents-changes-refresh");
    assert_eq!((p.comparisons(), sessions()), (asked + 1, 1));
    p.held.answer(asked, vec![added(Part::Unstaged, 73, &["* 18"])]);
    p.settle(cx);
    assert_eq!(p.comparisons(), asked + 1);

    p.store.update(cx, |s, cx| {
        s.bash = true;
        s.harness_launch = Some(Launched { kind: HarnessKind::Bash, version: None, bash: true, notice: None });
        cx.notify();
    });
    p.choose(cx, DiffScope::Session);
    p.away_and_back(cx);
    assert_eq!(sessions(), 2, "sous Bash, le diff de session finit à la copie de travail");
}

/// Une liste incomplète le dit avec la phrase de la carte du fil, et propose les commits de la branche
/// même s'il lui reste des fichiers. Complète, ou sans avance, elle ne propose rien.
#[gpui_kit::test]
fn un_apercu_incomplet_mene_aux_commits_de_la_branche(cx: &mut TestAppContext) {
    let p = Panel::ready(cx, 540.0, &["a.rs"]);
    assert_eq!((p.label(cx, "agents-changes-truncated"), p.label(cx, "agents-changes-versus")), (None, None));
    let partial = |files: &[&str]| ChangesSlot::Ready {
        data: Changes { truncated: true, ..changes(ChangesState::Ready, files.iter().map(|f| file(f)).collect()) },
    };
    p.slot(cx, partial(&["a.rs"]));
    assert_eq!(p.label(cx, "agents-changes-truncated").as_deref(), Some(partial_text()));
    p.frame(cx, |w, _| {
        assert!(w.find("diff-file:a.rs").visible());
        let (text, button) = (w.find("agents-changes-truncated").bounds(), w.find("agents-changes-versus").bounds());
        assert!(button.top() < w.find("diff-file:a.rs").bounds().top() && button.right() <= px(540.0) && text.right() <= px(540.0));
    });
    with_language(Language::French, || {
        assert_eq!(p.label(cx, "agents-changes-truncated").as_deref(), Some("Aperçu incomplet. Le harness n'a pas pu donner tous les changements."));
        assert_eq!(p.label(cx, "agents-changes-versus").as_deref(), Some("Historique vs main"));
    });
    // Vide, la liste le propose à sa place : un seul bouton.
    p.slot(cx, partial(&[]));
    p.frame(cx, |w, _| assert_eq!(w.find_all("agents-changes-versus").len(), 1));
    p.slot(cx, partial(&["a.rs"]));
    p.click(cx, "agents-changes-versus");
    assert_eq!(p.scope(cx), DiffScope::Branch("refs/heads/main".into()));
    // La portée choisie n'est pas incomplète.
    p.held.answer(0, vec![added(Part::Commits, 73, &["* 18"])]);
    p.settle(cx);
    assert_eq!((p.label(cx, "agents-changes-truncated"), p.label(cx, "agents-changes-versus")), (None, None));
}
