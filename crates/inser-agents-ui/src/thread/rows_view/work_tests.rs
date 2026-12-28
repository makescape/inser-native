//! DEV-INS-158 · Les replis du fil, avec les gestes natifs de GPUI.
use super::*;
use gpui_kit::{AnyWindowHandle, AppContext as _, Context, Entity, Render, Role, TestAppContext, test::TestWindowExt as _};
use inser_agents::thread::rows::ToolResult;

struct Steps {
    group: WorkRow,
    live: bool,
    opened: HashSet<String>,
    activations: Vec<String>,
    sent: bool,
}

impl Render for Steps {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let env = RowEnv {
            th: ThreadTheme::get(cx),
            task_id: "a".into(),
            open: Rc::new(self.opened.clone()),
            toggle: Rc::new(move |id, cx| {
                this.update(cx, |s, cx| {
                    s.activations.push(id.into());
                    if !s.opened.remove(id) {
                        s.opened.insert(id.into());
                    }
                    cx.notify();
                }).unwrap();
            }),
            now: 0,
            find: None,
        };
        let fold = FoldRow { id: "turn".into(), ts: 0, duration_ms: Some(3000), expanded: self.opened.contains("turn") };
        div().size_full().p(px(12.0)).child(fold_row(&fold, &env))
            .child(work_group(&self.group, self.live, &env, w, cx))
            .child(Button::new("send").child("Send").on_click(cx.listener(|s, _, _, _| s.sent = true)))
    }
}

fn open(cx: &mut TestAppContext, count: usize, live: bool) -> (AnyWindowHandle, Entity<Steps>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        let items = (0..count).map(|i| WorkItem::Tool(ToolItem {
            id: format!("step{i}"), ts: 0, name: "run_code".into(), title: None, engine: true,
            code: format!("echo {i}"),
            result: Some(ToolResult {
                status: if i == 1 { "error" } else { "ok" }.into(),
                output: Some(format!("step{i}")), error: (i == 1).then(|| "Échec".into()), images: 0,
            }),
        })).collect();
        gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| Steps {
            group: WorkRow { id: "g".into(), ts: 0, items },
            live, opened: HashSet::new(), activations: Vec::new(), sent: false,
        })).unwrap()
    })
}

#[gpui_kit::test]
fn espace_apres_un_clic_bascule_une_fois_le_groupe(cx: &mut TestAppContext) {
    let (window, steps) = open(cx, 3, false);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("group-g").role(), Some(Role::Button));
        assert_eq!(w.find("group-g").label(), Some("Ran 3 steps"));
        assert_eq!(w.find("group-g").expanded(), Some(false));
        w.click("group-g", cx);
        w.render_frame(cx);
        assert_eq!(w.find("group-g").expanded(), Some(true));
        assert_eq!(w.find("group-g").focused(), Some(true));
        w.press("space", cx);
        assert_eq!(w.find("group-g").expanded(), Some(false));
        assert_eq!(steps.read(cx).activations, ["g", "g"]);
        assert!(!steps.read(cx).sent);
    }).unwrap();
}

#[gpui_kit::test]
fn tour_groupe_et_etape_en_echec_se_parcourent_dans_les_deux_sens(cx: &mut TestAppContext) {
    let (window, steps) = open(cx, 3, false);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.blur(cx);
        w.press("tab", cx);
        assert_eq!(w.find("fold-turn").focused(), Some(true));
        w.press("enter", cx);
        assert_eq!(w.find("fold-turn").expanded(), Some(true));
        w.press("tab", cx);
        assert_eq!(w.find("group-g").focused(), Some(true));
        w.press("enter", cx);
        assert_eq!(w.find("group-g").expanded(), Some(true));
        w.press("tab", cx);
        assert_eq!(w.find("entry-head-step0").focused(), Some(true));
        w.press("tab", cx);
        let failed = w.find("entry-head-step1");
        assert_eq!(failed.focused(), Some(true));
        assert_eq!(failed.expanded(), Some(false));
        assert!(failed.visible());
        w.press("space", cx);
        assert_eq!(w.find("entry-head-step1").expanded(), Some(true));
        assert!(w.find("code-copy-step1").visible());
        w.press("enter", cx);
        assert_eq!(w.find("entry-head-step1").expanded(), Some(false));
        w.press("shift-tab", cx);
        assert_eq!(w.find("entry-head-step0").focused(), Some(true));
        w.press("shift-tab", cx);
        assert_eq!(w.find("group-g").focused(), Some(true));
        w.press("space", cx);
        assert_eq!(w.find("group-g").expanded(), Some(false));
        w.press("tab", cx);
        assert_eq!(w.find("send").focused(), Some(true));
        assert_eq!(steps.read(cx).activations, ["turn", "g", "step1", "step1", "g"]);
        assert!(!steps.read(cx).sent);
    }).unwrap();
}

#[gpui_kit::test]
fn groupe_en_cours_et_etape_sans_detail(cx: &mut TestAppContext) {
    let (window, steps) = open(cx, 2, true);
    steps.update(cx, |s, cx| {
        let WorkItem::Tool(tool) = &mut s.group.items[0] else { unreachable!() };
        tool.result = None;
        tool.code.clear();
        cx.notify();
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("live-g", cx);
        w.render_frame(cx);
        assert_eq!(w.find("live-g").focused(), Some(true));
        let plain = w.find("entry-head-step0");
        assert_eq!(plain.role(), Some(Role::Label));
        assert_eq!(plain.expanded(), None);
        w.press("tab", cx);
        assert_eq!(w.find("entry-head-step1").focused(), Some(true));
        w.press("shift-tab", cx);
        assert_eq!(w.find("live-g").focused(), Some(true));
        w.press("space", cx);
        assert_eq!(w.find("live-g").expanded(), Some(false));
        assert_eq!(steps.read(cx).activations, ["g", "g"]);
        assert!(!steps.read(cx).sent);
    }).unwrap();
}

#[gpui_kit::test]
fn outil_isole_et_clavier(cx: &mut TestAppContext) {
    let (window, steps) = open(cx, 1, false);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("group-g").is_none());
        w.click("entry-head-step0", cx);
        w.render_frame(cx);
        assert_eq!(w.find("entry-head-step0").expanded(), Some(true));
        w.press("space", cx);
        assert_eq!(w.find("entry-head-step0").expanded(), Some(false));
        assert_eq!(steps.read(cx).activations, ["step0", "step0"]);
        assert!(!steps.read(cx).sent);
    }).unwrap();
}

#[gpui_kit::test]
fn un_long_groupe_revele_le_bouton_focalise(cx: &mut TestAppContext) {
    let (window, _) = open(cx, 24, false);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("group-g", cx);
        w.render_frame(cx);
        let panel = w.find("entries-g").bounds();
        let last = "entry-head-step23";
        assert!(w.find(last).bounds().bottom() > panel.bottom());
        for i in 0..24 {
            w.press("tab", cx);
            let step = w.find(SharedString::from(format!("entry-head-step{i}")));
            assert_eq!(step.focused(), Some(true), "étape {i}");
            assert!(step.visible() && step.bounds().top() >= panel.top() && step.bounds().bottom() <= panel.bottom(), "{i}: {:?}, {:?}", step.bounds(), panel);
        }
        for _ in 1..24 {
            w.press("shift-tab", cx);
        }
        let first = w.find("entry-head-step0");
        assert_eq!(first.focused(), Some(true));
        assert!(first.visible() && first.bounds().top() >= panel.top());
    }).unwrap();
}

/// Le fil complet remesure ses lignes quand le groupe change de hauteur. Son champ
/// contient déjà un message envoyable lorsque le focus passe aux étapes.
#[gpui_kit::test]
fn dans_le_fil_le_clavier_reste_sur_les_etapes_et_le_brouillon_reste_intact(cx: &mut TestAppContext) {
    use crate::thread::view::ThreadView;
    use gpui_kit::Focusable as _;
    use inser_agents::compose::drafts::{Draft, DraftsStore};
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::{Block, Entry, Executor, HarnessClient, PermissionMode, Role as Author, set_harness_client};
    use inser_agents::harness::mock::{MockHarness, MockOptions};
    use inser_agents::persist::{Storage, set_storage};
    use inser_agents::store::HarnessLink;
    use serde_json::json;

    let mock = MockHarness::new(MockOptions::instant());
    let (window, thread) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        crate::init(cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.rpc_protocol = Some(3);
            s.tasks.insert("a".into(), serde_json::from_value(json!({"taskId":"a","repo":"/r","engine":"claude","state":"idle"})).unwrap());
            s.models.insert("claude".into(), vec![]);
            s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
            let log = s.logs.entry("a".into()).or_default();
            log.loaded = true;
            let entry = |seq, role, content| Entry { v: 1, seq, ts_ms: seq * 1000, turn: Some(1), role, message: None, content, origin: None };
            log.entries.push(entry(1, Author::User, vec![Block::text("Vérifie.")]));
            for i in 0..3 {
                let id = format!("appel-{i}");
                log.entries.push(entry(2 + 2 * i, Author::Assistant, vec![Block::ToolUse {
                    id: id.clone(), name: "run_code".into(), input: json!({"code":format!("print({i})")}), executor: Executor::Harness,
                }]));
                log.entries.push(entry(3 + 2 * i, Author::Tool, vec![Block::ToolResult {
                    tool_use_id: id, status: if i == 1 { "error" } else { "ok" }.into(),
                    output: None, error: (i == 1).then(|| "Échec".into()), images: None,
                }]));
            }
            log.entries.push(entry(8, Author::Assistant, vec![Block::text("Terminé.")]));
            s
        });
        AgentsStore::set_global(cx, store);
        DraftsStore::global(cx).update(cx, |d, cx| d.set_draft("a", Draft::text("À garder"), cx));
        gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| ThreadView::new("a", w, cx))).unwrap()
    });
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.focus(&thread.read(cx).composer().focus_handle(cx), cx);
        w.render_frame(cx);
        w.click("fold-fold:work:2:0", cx);
        w.press("tab", cx);
        let group = "group-work:2:0";
        assert_eq!(w.find(group).focused(), Some(true));
        w.press("enter", cx);
        assert_eq!(w.find(group).expanded(), Some(true));
        w.press("tab", cx);
        w.press("tab", cx);
        let failed = "entry-head-4:0";
        assert_eq!(w.find(failed).focused(), Some(true));
        w.press("space", cx);
        assert_eq!(w.find(failed).expanded(), Some(true));
        w.press("enter", cx);
        assert_eq!(w.find(failed).expanded(), Some(false));
    }).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(DraftsStore::global(cx).read(cx).draft("a").text, "À garder");
        assert!(AgentsStore::global(cx).read(cx).queues.is_empty());
        assert!(mock.calls_to("harness_send").is_empty());
    });
}
