//! La liste continue dans sa vraie vue : repli, en-tête collant, mesures, retour à la ligne, espaces
//! ignorés, lignes masquées, sélection, portées, et ce que coûte un gros diff.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures::FutureExt as _;
use futures::channel::oneshot;
use futures::future::LocalBoxFuture;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Entity, ListOffset, ScrollDelta, TestAppContext, WindowBounds, WindowOptions,
    point, px, size, test::TestWindowExt as _,
};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::compose::notes::hidden::{BlockRequest, BlockSource, set_block_source};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{Changes, DiffKind, DiffLine, FileChange, FileStatus};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::review::code_lines::LineKey;
use inser_agents::review::diff_list::Item;
use inser_agents::review::diff_view::DiffView;
use inser_agents::review::files::compare::{CompareSource, DiffCompare, DiffScope};
use inser_agents::store::{AgentsStore, ChangesSlot, HarnessLink};
use inser_core::git::compare::{Bound, ChangeStatus, ComparedFile, ComparedLine, Comparison, LocalSummary, Omitted, Part, Scope, Whole};
use inser_core::git::read_lines::LineBlock;

use super::super::code_lines::Selection;
use super::{DiffList, GAP_HEIGHT, HEADER_HEIGHT};

const BASE: &str = "0000000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const POINT: &str = "1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[derive(Clone)]
pub(super) struct Bench {
    pub(super) window: AnyWindowHandle,
    pub(super) list: Entity<DiffList>,
    pub(super) drafts: Entity<DraftsStore>,
    pub(super) store: Entity<AgentsStore>,
}

/// La liste d'une session « cible » dont le diff est `files`, dans une fenêtre de `space` px.
pub(super) fn bench(
    cx: &mut TestAppContext, repo: &str, (base, point): (&str, Option<&str>), files: Vec<FileChange>, space: (f32, f32),
) -> Bench {
    let mut data: Changes = serde_json::from_value(serde_json::json!({"state": "ready", "repo": repo, "base": base, "checkpoint": point})).unwrap();
    data.files = files;
    let repo = repo.to_string();
    cx.update(move |cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        let store = cx.new(move |_| {
            let mut s = AgentsStore::empty();
            s.link = HarnessLink::Ready;
            s.connected = true;
            let task = serde_json::from_value(serde_json::json!({"taskId": "cible", "repo": repo, "engine": "codex", "state": "running"})).unwrap();
            s.tasks.insert("cible".into(), task);
            s.changes.insert("cible".into(), ChangesSlot::Ready { data });
            s
        });
        AgentsStore::set_global(cx, store.clone());
        let drafts = DraftsStore::global(cx);
        drafts.update(cx, |d, cx| d.load(cx));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(space.0), px(space.1)) })),
            ..Default::default()
        };
        let (window, list) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| DiffList::new("cible", w, cx))).unwrap();
        Bench { window, list, drafts, store }
    })
}

impl Bench {
    /// Déplie un fichier, comme un clic sur son en-tête.
    pub(super) fn open(&self, cx: &mut TestAppContext, path: &str) {
        self.list.update(cx, |l, cx| {
            let file = l.files.iter().position(|e| e.key.path == path).unwrap_or_else(|| panic!("{path} absent"));
            l.set_open(file, true, cx);
        });
        self.frame(cx);
    }

    /// Deux images : la seconde connaît les hauteurs mesurées par la première.
    fn frame(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, w, cx| {
            w.render_frame(cx);
            w.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn items(&self, cx: &mut TestAppContext) -> Vec<Item> {
        self.list.read_with(cx, |l, _| l.items.clone())
    }

    fn height(&self, cx: &mut TestAppContext, ix: usize) -> f32 {
        self.list.read_with(cx, |l, _| f32::from(l.list.bounds_for_item(ix).unwrap_or_else(|| panic!("élément {ix} non mesuré")).size.height))
    }

    fn prefs(&self, cx: &mut TestAppContext, change: impl FnOnce(&mut inser_agents::review::diff_view::DiffPrefs)) {
        cx.update(|cx| DiffView::global(cx).update(cx, |v, cx| v.change(change, cx)));
        cx.run_until_parked();
        self.frame(cx);
    }
}

impl DiffList {
    /// Sélectionne les lignes montrées de `from` à `to` du fichier `path`, entières, dans ce sens.
    pub(super) fn select_rows(&mut self, path: &str, from: usize, to: usize, cx: &mut gpui_kit::Context<Self>) {
        let file = self.files.iter().position(|e| e.key.path == path).unwrap();
        let at = |row: usize| self.items.iter().position(|i| *i == Item::Line { file, row }).unwrap();
        let (a, b) = (at(from), at(to));
        let len = |ix: usize| self.text_of(ix, cx).unwrap().len();
        self.selection = Some(if b >= a {
            Selection { anchor: (a, 0), head: (b, len(b)) }
        } else {
            Selection { anchor: (a, len(a)), head: (b, 0) }
        });
        self.remember(cx);
        cx.notify();
    }
}

fn line(a: Option<i64>, b: Option<i64>, text: &str) -> DiffLine {
    let kind = match (a, b) {
        (Some(_), Some(_)) => DiffKind::Context,
        (Some(_), None) => DiffKind::Del,
        _ => DiffKind::Add,
    };
    DiffLine { kind, a, b, text: text.into() }
}

fn change(path: &str, status: FileStatus, lines: Vec<DiffLine>) -> FileChange {
    let count = |kind| lines.iter().filter(|l| l.kind == kind).count() as u32;
    FileChange { old_path: None, path: path.into(), status, add: count(DiffKind::Add), del: count(DiffKind::Del), binary: false, lines }
}

/// Les fichiers des captures de T3 Code : modifié, binaire, ajouté, test, long, supprimé.
fn invoice() -> Vec<FileChange> {
    let step = |n: i64| format!("export const line{n} = (value: number) => value * {n}; // rounding step {n}");
    let mut long: Vec<DiffLine> = (7..=9).map(|n| line(Some(n), Some(n), &step(n))).collect();
    long.push(line(Some(10), None, &step(10)));
    long.push(line(None, Some(10), "export const line10 = (value: number) => Math.round(value * 10); // rounding step 10"));
    long.extend((11..=13).map(|n| line(Some(n), Some(n), &step(n))));
    long.extend((27..=29).map(|n| line(Some(n), Some(n), &step(n))));
    long.push(line(Some(30), None, &step(30)));
    long.extend((31..=33).map(|n| line(Some(n), Some(n - 1), &step(n))));
    let mut logo = change("logo.bin", FileStatus::M, vec![]);
    logo.binary = true;
    vec![
        change("app.py", FileStatus::M, vec![line(Some(1), None, "a = 1"), line(None, Some(1), "a  =  1")]),
        logo,
        change("src/lib/added.ts", FileStatus::A, vec![line(None, Some(1), "un"), line(None, Some(2), "deux")]),
        change("src/lib/invoice.test.ts", FileStatus::M, vec![line(Some(1), None, "x"), line(None, Some(1), "y")]),
        change("src/lib/invoice.ts", FileStatus::M, long),
        change("src/lib/old.ts", FileStatus::D, vec![line(Some(1), None, "vieux")]),
    ]
}

/// Le nom lit le fichier du bon dossier dans l'onglet Fichiers. Le reste de l'en-tête
/// continue à déplier, sans jamais demander de lecture pour une entrée non admissible.
#[gpui_kit::test]
fn file_name_opens_only_the_current_session_preview(cx: &mut TestAppContext) {
    use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
    use inser_agents::review::tabs::{ReviewTab, ReviewTabs, active_tab};

    let m = MockHarness::new(MockOptions::instant());
    let mut files = invoice();
    for path in ["../prive.rs", ".git/config", "/autre/f.rs", "https://exemple.invalid", "dossier/", "app.py:42", "app.py#L3"] {
        files.push(change(path, FileStatus::A, vec![line(None, Some(1), "x")]));
    }
    let b = bench(cx, "/r", (BASE, Some(POINT)), files, (600., 620.));
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(m.clone()))));
    b.frame(cx);
    cx.update_window(b.window, |_, w, cx| {
        w.click("diff-file-path:src/lib/invoice.ts", cx);
        w.render_frame(cx);
        let opened = |cx: &gpui_kit::App| {
            let list = b.list.read(cx);
            let file = list.files.iter().position(|f| f.key.path == "src/lib/invoice.ts").unwrap();
            list.is_open(file)
        };
        assert!(!opened(cx));
        assert_eq!(active_tab(&ReviewTabs::global(cx).read(cx).tabs("cible")), &ReviewTab::Files);
        w.click("diff-file-path:app.py#L3", cx);
        for path in ["logo.bin", "src/lib/old.ts", "../prive.rs", ".git/config", "/autre/f.rs", "https://exemple.invalid", "dossier", "app.py:42"] {
            let id = format!("diff-file-path:{path}");
            assert_ne!(w.find(id).role(), Some(gpui_kit::Role::Button), "{path}");
        }
        // Pendant une déconnexion, le dernier statut prêt ne suffit pas à autoriser une lecture.
        b.store.update(cx, |s, cx| {
            s.connected = false;
            cx.notify();
        });
        w.render_frame(cx);
        assert_ne!(w.find("diff-file-path:src/lib/invoice.ts").role(), Some(gpui_kit::Role::Button));
        b.store.update(cx, |s, cx| {
            s.connected = true;
            s.link = HarnessLink::Lost { reason: "hors ligne".into(), attempts: None };
            cx.notify();
        });
        w.render_frame(cx);
        w.click("diff-file-path:src/lib/invoice.ts", cx);
        w.render_frame(cx);
        assert!(opened(cx));
    }).unwrap();
    cx.run_until_parked();
    assert_eq!(m.calls_to("harness_read_file"), [
        serde_json::json!({"taskId":"cible","path":"src/lib/invoice.ts"}),
        serde_json::json!({"taskId":"cible","path":"app.py#L3"}),
    ]);
}

/// Même avec l'arbre déployé, le chevron et le nom restent deux cibles distinctes.
#[gpui_kit::test]
fn narrow_preview_keeps_the_chevron_available(cx: &mut TestAppContext) {
    use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};

    let m = MockHarness::new(MockOptions::instant());
    let path = "profond/encore/une autre section/note.py";
    let file = change(path, FileStatus::A, vec![line(None, Some(1), "x")]);
    let b = bench(cx, "/r", (BASE, Some(POINT)), vec![file], (160., 420.));
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(m.clone()))));
    b.frame(cx);
    cx.update_window(b.window, |_, w, cx| {
        let name = w.find(format!("diff-file-path:{path}"));
        let bounds = name.bounds();
        assert_eq!(name.role(), Some(gpui_kit::Role::Button));
        assert!(bounds.left() >= px(20.) && bounds.size.width > px(12.) && bounds.right() <= px(160.), "{bounds:?}");
        let p = point(px(12.), px(16.));
        for expected in [true, false] {
            w.drag(p, p, cx);
            w.render_frame(cx);
            assert_eq!(b.list.read(cx).is_open(0), expected);
        }
        assert!(m.calls_to("harness_read_file").is_empty());
        w.click(format!("diff-file-path:{path}"), cx);
    }).unwrap();
    cx.run_until_parked();
    assert_eq!(m.calls_to("harness_read_file"), [serde_json::json!({"taskId":"cible","path":path})]);
}

/// Départ : tous les fichiers, repliés, chacun sous son en-tête de 32 px ; un clic déplie, « tout »
/// déplie ou replie.
#[gpui_kit::test]
fn tous_les_fichiers_replies_puis_deplies(cx: &mut TestAppContext) {
    let b = bench(cx, "/r", (BASE, Some(POINT)), invoice(), (540.0, 700.0));
    b.frame(cx);
    assert_eq!(b.items(cx), (0..6).map(|file| Item::Header { file }).collect::<Vec<_>>());
    cx.update_window(b.window, |_, w, cx| {
        let tops: Vec<f32> = ["app.py", "logo.bin", "src/lib/added.ts", "src/lib/invoice.test.ts", "src/lib/invoice.ts", "src/lib/old.ts"]
            .iter()
            .map(|p| f32::from(w.find(format!("diff-file:{p}")).bounds().top()))
            .collect();
        assert!(tops.windows(2).all(|t| t[1] - t[0] == HEADER_HEIGHT), "{tops:?}");
        let header = w.find("diff-file:src/lib/invoice.ts");
        assert_eq!(header.label(), Some("src/lib/invoice.ts, modified, +1 −2"));
        // Un binaire n'a pas de compteur : zéro serait faux.
        assert_eq!(w.find("diff-file:logo.bin").label(), Some("logo.bin, modified"));
        // Le survol est en retrait des bords.
        assert!(header.bounds().left() >= px(4.0) && header.bounds().right() <= px(536.0));
        w.click("diff-file:src/lib/invoice.ts", cx);
        w.render_frame(cx);
    })
    .unwrap();
    let items = b.items(cx);
    // Un seul séparateur ici : sans dépôt lisible, la fin du fichier n'en a pas.
    assert_eq!(items[5..7], [Item::Gap { file: 4, gap: 0 }, Item::Line { file: 4, row: 0 }]);
    assert_eq!(items.iter().filter(|i| matches!(i, Item::Gap { .. })).count(), 2);
    b.frame(cx);
    assert_eq!((b.height(cx, 5), b.height(cx, 4)), (GAP_HEIGHT, HEADER_HEIGHT));
    cx.update_window(b.window, |_, w, _| {
        assert_eq!(w.find("diff-gap:src/lib/invoice.ts:1").label(), Some("6 unmodified lines"));
        assert_eq!(w.find("diff-gap:src/lib/invoice.ts:14").label(), Some("13 unmodified lines"));
    })
    .unwrap();
    // Tout replier, puis tout déplier : chaque fichier dit ses lignes, ou pourquoi il n'en a pas.
    b.list.update(cx, |l, cx| {
        assert!(l.any_open());
        l.toggle_all(cx);
        assert!(!l.any_open());
        l.toggle_all(cx);
    });
    b.frame(cx);
    cx.update_window(b.window, |_, w, _| {
        assert_eq!(w.find("diff-detail:logo.bin").label(), Some("Binary file: no text diff."));
        assert_eq!(w.find("diff-detail:app.py").label(), Some("Only whitespace changed. Show whitespace changes to see it."));
    })
    .unwrap();
}

/// Une colonne de numéros de deux cellules, ses chiffres et une cellule ; lignes de 20 px ; le code
/// n'a ni « + » ni « - ».
#[gpui_kit::test]
fn une_colonne_de_numeros_et_des_lignes_de_vingt(cx: &mut TestAppContext) {
    let b = bench(cx, "/r", (BASE, Some(POINT)), invoice(), (1200.0, 700.0));
    b.open(cx, "src/lib/invoice.ts");
    let first = b.items(cx).iter().position(|i| matches!(i, Item::Line { .. })).unwrap();
    assert_eq!(b.height(cx, first), 20.0);
    b.list.read_with(cx, |l, cx| {
        let cell = f32::from(l.char_w);
        assert_eq!(f32::from(l.gutter(4, cx)), cell * 5.0, "deux chiffres");
        // Le code commence une cellule après la gouttière et son filet de 2 px.
        let text = l.painted.borrow().get(&(first, true)).unwrap().bounds();
        assert!((f32::from(text.left()) - (cell * 6.0 + 2.0)).abs() < 1.0, "{text:?}");
    });
    b.list.update(cx, |l, cx| l.select_rows("src/lib/invoice.ts", 3, 4, cx));
    let copied = b.list.read_with(cx, |l, cx| l.selection_text(cx)).unwrap();
    assert!(copied.starts_with("export const line10") && !copied.contains("\n+") && !copied.contains("\n-"), "{copied}");
}

/// Une longue ligne revient à la ligne, ou se lit en défilant de côté ; l'autre fichier ne bouge pas.
#[gpui_kit::test]
fn retour_a_la_ligne_ou_defilement_horizontal(cx: &mut TestAppContext) {
    let b = bench(cx, "/r", (BASE, Some(POINT)), invoice(), (400.0, 700.0));
    b.open(cx, "src/lib/invoice.ts");
    let long = b.items(cx).iter().position(|i| *i == Item::Line { file: 4, row: 4 }).unwrap();
    assert!(b.height(cx, long) >= 40.0, "{}", b.height(cx, long));
    b.prefs(cx, |p| p.wrap = false);
    assert_eq!(b.height(cx, long), 20.0);
    let shift = |cx: &mut TestAppContext| b.list.read_with(cx, |l, _| l.shift.values().copied().next().unwrap_or(0.0));
    cx.update_window(b.window, |_, w, cx| w.scroll("diff-list", ScrollDelta::Pixels(point(px(-40.0), px(0.0))), cx)).unwrap();
    assert_eq!(shift(cx), 40.0);
    // Jamais au-delà de la plus longue ligne.
    cx.update_window(b.window, |_, w, cx| w.scroll("diff-list", ScrollDelta::Pixels(point(px(-9000.0), px(0.0))), cx)).unwrap();
    let (most, longest) = (shift(cx), b.list.read_with(cx, |l, cx| l.body(4, cx).longest as f32 * f32::from(l.char_w)));
    assert!(most > 40.0 && most < longest, "{most} / {longest}");
    assert_eq!(b.list.read_with(cx, |l, _| l.shift.len()), 1);
}

/// Les espaces ignorés retirent leurs changements des lignes et des compteurs ; les montrer les rend.
#[gpui_kit::test]
fn espaces_ignores_puis_montres(cx: &mut TestAppContext) {
    let b = bench(cx, "/r", (BASE, Some(POINT)), invoice(), (540.0, 700.0));
    b.open(cx, "app.py");
    let seen = |cx: &mut TestAppContext| b.list.read_with(cx, |l, _| (l.summaries()[0].add, l.summaries()[0].del, l.totals()));
    assert_eq!(seen(cx), (0, 0, (4, 4)));
    assert!(b.items(cx).contains(&Item::Detail { file: 0 }));
    b.prefs(cx, |p| p.ignore_spaces = false);
    assert_eq!(seen(cx), (1, 1, (5, 5)));
    assert!(b.items(cx).contains(&Item::Line { file: 0, row: 1 }) && !b.items(cx).contains(&Item::Detail { file: 0 }));
}

/// Un fichier ouvert depuis le fil arrive déplié et visible, même hors de vue et même de test.
#[gpui_kit::test]
fn un_fichier_demande_par_le_fil_est_deplie_et_visible(cx: &mut TestAppContext) {
    let mut files: Vec<FileChange> = (0..60).map(|n| change(&format!("src/f{n:02}.rs"), FileStatus::A, vec![line(None, Some(1), "a")])).collect();
    files.push(change("tests/z.rs", FileStatus::A, (1..=80).map(|n| line(None, Some(n), "z")).collect()));
    let b = bench(cx, "/r", (BASE, Some(POINT)), files, (540.0, 400.0));
    b.prefs(cx, |p| p.hide_tests = true);
    assert_eq!(b.list.read_with(cx, |l, _| (l.files.len(), l.hidden_tests())), (60, 1));
    b.list.update(cx, |l, cx| l.reveal_file("tests/z.rs", cx));
    b.frame(cx);
    cx.update_window(b.window, |_, w, _| {
        let header = w.find("diff-file:tests/z.rs");
        assert!(header.visible());
        assert!(header.bounds().top() < px(HEADER_HEIGHT));
        assert!(w.find("diff-comment:tests/z.rs:R1").visible());
    })
    .unwrap();
    assert_eq!(b.list.read_with(cx, |l, _| l.hidden_tests()), 0);
    // L’exception demandée depuis le fil ne survit pas à un nouveau choix du filtre.
    b.prefs(cx, |p| p.hide_tests = false);
    b.prefs(cx, |p| p.hide_tests = true);
    assert_eq!(b.list.read_with(cx, |l, _| l.hidden_tests()), 1);
}

/// En lisant un fichier, son en-tête reste en haut ; le suivant le pousse ; replié de là, la liste
/// revient à lui.
#[gpui_kit::test]
fn l_en_tete_colle_et_replie(cx: &mut TestAppContext) {
    let long = |path: &str| change(path, FileStatus::A, (1..=100).map(|n| line(None, Some(n), &format!("ligne {n}"))).collect());
    let b = bench(cx, "/r", (BASE, Some(POINT)), vec![long("a.rs"), long("b.rs")], (540.0, 400.0));
    b.open(cx, "a.rs");
    b.open(cx, "b.rs");
    cx.update_window(b.window, |_, w, _| assert!(w.try_find("sticky-diff-file:a.rs").is_none(), "au repos, un seul en-tête")).unwrap();
    b.list.update(cx, |l, cx| {
        l.list.scroll_to(ListOffset { item_ix: 40, offset_in_item: px(5.0) });
        cx.notify();
    });
    b.frame(cx);
    cx.update_window(b.window, |_, w, _| {
        let sticky = w.find("sticky-diff-file:a.rs");
        assert_eq!(sticky.label(), Some("a.rs, added, +100 −0"));
        assert_eq!(sticky.bounds().top(), px(2.0));
    })
    .unwrap();
    // L'en-tête de b.rs arrive à 8 px du haut (l'espace sous a.rs) : celui de a.rs remonte de 24.
    let next = b.list.read_with(cx, |l, _| l.headers[1]);
    b.list.update(cx, |l, cx| {
        l.list.scroll_to(ListOffset { item_ix: next - 1, offset_in_item: px(0.0) });
        cx.notify();
    });
    b.frame(cx);
    cx.update_window(b.window, |_, w, cx| {
        assert_eq!(w.find("sticky-diff-file:a.rs").bounds().top(), px(2.0 - 24.0));
        w.render_frame(cx);
    })
    .unwrap();
    b.list.update(cx, |l, cx| {
        l.list.scroll_to(ListOffset { item_ix: 60, offset_in_item: px(0.0) });
        cx.notify();
    });
    b.frame(cx);
    cx.update_window(b.window, |_, w, cx| w.click("sticky-diff-file:a.rs", cx)).unwrap();
    b.frame(cx);
    b.list.read_with(cx, |l, _| {
        assert_eq!((l.is_open(0), l.is_open(1)), (false, true));
        assert_eq!(l.list.logical_scroll_top().item_ix, 0);
    });
}

/// La même ligne logique reste choisie d'une présentation à l'autre, et la ligne du haut aussi.
#[gpui_kit::test]
fn cote_a_cote_garde_la_ligne_choisie(cx: &mut TestAppContext) {
    let b = bench(cx, "/r", (BASE, Some(POINT)), invoice(), (900.0, 700.0));
    b.open(cx, "src/lib/invoice.ts");
    // « Math.round » : cinquième ligne unifiée.
    b.list.update(cx, |l, cx| l.select_rows("src/lib/invoice.ts", 4, 4, cx));
    b.prefs(cx, |p| p.split = true);
    b.list.read_with(cx, |l, cx| {
        assert_eq!(l.logical, Some((l.files[4].key.clone(), LineKey { old: None, new: Some(10) }, None)));
        let at = l.selection.unwrap().head.0;
        assert_eq!(l.items[at], Item::Pair { file: 4, pair: 3 });
        assert!(l.text_of(at, cx).unwrap().contains("Math.round"));
        // Deux moitiés égales.
        let (left, right) = (l.painted.borrow()[&(at, false)].bounds(), l.painted.borrow()[&(at, true)].bounds());
        assert_eq!(right.left() - left.left(), px(450.0));
    });
    b.prefs(cx, |p| p.split = false);
    b.list.read_with(cx, |l, _| assert_eq!(l.items[l.selection.unwrap().head.0], Item::Line { file: 4, row: 4 }));
}

/// Le choix « Dernier tour » peut changer de cible sans changer de portée ni de numéros.
#[gpui_kit::test]
fn dev_ins_191_la_selection_appartient_au_tour_affiche(cx: &mut TestAppContext) {
    use inser_agents::review::code_lines::DiffFile;
    use inser_agents::review::files::compare::{ScopeState, ScopeView, TaskDiff};

    let b = bench(cx, "/r", (BASE, Some(POINT)), vec![], (580., 410.));
    let compare = cx.update(DiffCompare::global);
    let show = |cx: &mut TestAppContext, turn, text| {
        let scope = DiffScope::LastTurn;
        let bound = |oid: &str| Bound { label: oid.into(), oid: Some(oid.into()), ancestor_of: None };
        let file = change("prix.py", FileStatus::M, vec![line(Some(1), None, "p = 1"), line(None, Some(1), text)]);
        let state = match turn {
            Some(n) => ScopeState::Ready(ScopeView {
                checkout: None, scope: scope.clone(), repo: "/r".into(), base: bound(BASE), head: bound(POINT), turn: Some(n), private: true,
                files: vec![DiffFile::from_harness(&file)], files_omitted: 0, local: LocalSummary::default(), worktree_stamp: None,
            }),
            None => ScopeState::Unavailable("Tour indisponible".into()),
        };
        compare.update(cx, |d, cx| {
            d.tasks.insert("cible".into(), TaskDiff { scope, state });
            cx.notify();
        });
        b.frame(cx);
    };
    let select = |cx: &mut TestAppContext| b.list.update(cx, |l, cx| l.select_rows("prix.py", 1, 1, cx));
    let selected = |cx: &mut TestAppContext| b.list.read_with(cx, |l, cx| l.selection_text(cx));
    show(cx, Some(1), "p = 2");
    b.open(cx, "prix.py");
    select(cx);
    show(cx, Some(1), "p = 2");
    assert_eq!(selected(cx).as_deref(), Some("p = 2"));
    show(cx, Some(2), "p = 3");
    assert_eq!(selected(cx), None);
    select(cx);
    show(cx, Some(3), "p = 3");
    assert_eq!(selected(cx), None, "même texte, autre tour");
    select(cx);
    show(cx, None, "");
    show(cx, Some(3), "p = 3");
    assert_eq!(selected(cx), None, "un relevé retiré ne rétablit pas la sélection");
}

#[gpui_kit::test]
fn dev_ins_199_les_lignes_et_la_selection_ne_suivent_pas_une_autre_racine(cx: &mut TestAppContext) {
    use inser_agents::review::code_lines::DiffFile;
    use inser_agents::review::files::compare::{ScopeState, ScopeView, TaskDiff};

    let b = bench(cx, "/copie", (BASE, None), vec![], (580., 410.));
    b.store.update(cx, |s, _| s.tasks.get_mut("cible").unwrap().repo = "/projet".into());
    let scope = DiffScope::Branch("main".into());
    let bound = |oid: &str| Bound { label: oid.into(), oid: Some(oid.into()), ancestor_of: None };
    let file = change("sillon.txt", FileStatus::A, vec![line(None, Some(1), "SEIGLE")]);
    let state = ScopeState::Ready(ScopeView {
        checkout: None, scope: scope.clone(), repo: "/copie".into(), base: bound(BASE), head: bound(POINT), turn: None, private: false,
        files: vec![DiffFile::from_harness(&file)], files_omitted: 0, local: LocalSummary::default(), worktree_stamp: None,
    });
    cx.update(|cx| DiffCompare::global(cx).update(cx, |d, cx| {
        d.tasks.insert("cible".into(), TaskDiff { scope, state });
        cx.notify();
    }));
    b.frame(cx);
    b.open(cx, "sillon.txt");
    b.list.update(cx, |l, cx| l.select_rows("sillon.txt", 0, 0, cx));
    assert_eq!(b.list.read_with(cx, |l, cx| l.selection_text(cx)).as_deref(), Some("SEIGLE"));
    b.store.update(cx, |s, cx| {
        let Some(ChangesSlot::Ready { data }) = s.changes.get_mut("cible") else { unreachable!() };
        data.repo = "/projet".into();
        cx.notify();
    });
    b.frame(cx);
    b.list.read_with(cx, |l, cx| {
        assert!(l.files.is_empty());
        assert!(l.selection_text(cx).is_none());
    });
}

/// À la souris : du texte d'un fichier au suivant, sans les numéros ni les en-têtes ; un mot au
/// double clic ; dans la gouttière, des lignes entières et leur remarque.
#[gpui_kit::test]
fn selection_a_la_souris_et_copie(cx: &mut TestAppContext) {
    let files = vec![
        change("a.txt", FileStatus::A, vec![line(None, Some(1), "alpha beta"), line(None, Some(2), "gamma")]),
        change("b.txt", FileStatus::A, vec![line(None, Some(1), "delta"), line(None, Some(2), "epsilon")]),
    ];
    let b = bench(cx, "/r", (BASE, Some(POINT)), files, (540.0, 400.0));
    b.open(cx, "a.txt");
    b.open(cx, "b.txt");
    // Le milieu d'un caractère d'une ligne peinte.
    let at = |cx: &mut TestAppContext, item: Item, col: f32| {
        b.list.read_with(cx, |l, _| {
            let ix = l.items.iter().position(|i| *i == item).unwrap();
            let text = l.painted.borrow()[&(ix, true)].bounds();
            text.origin + point(l.char_w * col, px(10.0))
        })
    };
    let (from, to) = (at(cx, Item::Line { file: 0, row: 0 }, 6.1), at(cx, Item::Line { file: 1, row: 0 }, 3.1));
    cx.update_window(b.window, |_, w, cx| {
        w.drag(from, to, cx);
        w.press("secondary-c", cx);
        assert_eq!(cx.read_from_clipboard().and_then(|i| i.text()).as_deref(), Some("beta\ngamma\ndel"));
        w.press("secondary-a", cx);
        w.press("secondary-c", cx);
        assert_eq!(cx.read_from_clipboard().and_then(|i| i.text()).as_deref(), Some("alpha beta\ngamma\ndelta\nepsilon"));
    })
    .unwrap();
    // De la gouttière, deux lignes : une remarque sur les deux.
    let gutter = |p: gpui_kit::Point<gpui_kit::Pixels>| point(px(10.0), p.y);
    let (one, two) = (at(cx, Item::Line { file: 1, row: 0 }, 0.0), at(cx, Item::Line { file: 1, row: 1 }, 0.0));
    cx.update_window(b.window, |_, w, cx| {
        w.drag(gutter(one), gutter(two), cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note").label(), Some("Comment on lines 1–2 (after) of b.txt"));
    })
    .unwrap();
}

fn prices(cx: &mut TestAppContext) -> Bench {
    let file = change("remise.py", FileStatus::M, vec![
        line(Some(1), Some(1), "def remise(prix):"),
        line(Some(2), None, "    return prix * 0.80"),
        line(Some(3), None, "# ancienne règle"),
        line(None, Some(2), "    return prix * 0.70"),
        line(None, Some(3), "# nouvelle règle"),
        line(None, Some(4), "# uniquement après"),
        line(Some(4), Some(5), "fin"),
    ]);
    let b = bench(cx, "/r", (BASE, Some(POINT)), vec![file], (900.0, 620.0));
    b.open(cx, "remise.py");
    b.prefs(cx, |p| p.split = true);
    b
}

fn pair_point(b: &Bench, cx: &mut TestAppContext, pair: usize, x: f32) -> gpui_kit::Point<gpui_kit::Pixels> {
    b.list.read_with(cx, |l, _| {
        let ix = l.items.iter().position(|i| *i == Item::Pair { file: 0, pair }).unwrap();
        l.list.bounds_for_item(ix).unwrap().origin + point(px(x), px(10.))
    })
}

#[gpui_kit::test]
fn split_gutter_comments_only_the_clicked_side(cx: &mut TestAppContext) {
    let b = prices(cx);
    for (x, side) in [(8., "before"), (458., "after")] {
        let p = pair_point(&b, cx, 1, x);
        cx.update_window(b.window, |_, w, cx| {
            w.drag(p, p, cx);
            w.render_frame(cx);
            let label = format!("Comment on line 2 ({side}) of remise.py");
            assert_eq!(w.find("diff-note").label(), Some(label.as_str()));
            w.click("diff-note-cancel", cx);
        }).unwrap();
        b.frame(cx);
    }
}

#[gpui_kit::test]
fn split_copy_keeps_the_selected_price_and_skips_empty_cells(cx: &mut TestAppContext) {
    let b = prices(cx);
    let p = pair_point(&b, cx, 1, 100.);
    let end = pair_point(&b, cx, 4, 100.);
    cx.update_window(b.window, |_, w, cx| {
        w.drag(p, p, cx);
        w.press("secondary-c", cx);
        assert_eq!(cx.read_from_clipboard().and_then(|i| i.text()).as_deref(), Some("    return prix * 0.80"));
        w.drag(p, end, cx);
        w.press("secondary-c", cx);
        assert_eq!(cx.read_from_clipboard().and_then(|i| i.text()).as_deref(), Some("    return prix * 0.80\n# ancienne règle\nfin"));
        w.press("secondary-a", cx);
        w.press("secondary-c", cx);
        assert_eq!(cx.read_from_clipboard().and_then(|i| i.text()).as_deref(), Some("def remise(prix):\n    return prix * 0.80\n# ancienne règle\nfin"));
    }).unwrap();
}

#[gpui_kit::test]
fn split_keyboard_extends_the_left_column_and_can_switch_sides(cx: &mut TestAppContext) {
    let b = prices(cx);
    let p = pair_point(&b, cx, 1, 100.);
    cx.update_window(b.window, |_, w, cx| {
        w.drag(p, p, cx);
        w.press("right", cx);
        w.press("secondary-c", cx);
        assert_eq!(cx.read_from_clipboard().and_then(|i| i.text()).as_deref(), Some("    return prix * 0.70"));
        w.press("left", cx);
        w.press("shift-down", cx);
        w.press("shift-down", cx);
        w.press("secondary-c", cx);
        assert_eq!(cx.read_from_clipboard().and_then(|i| i.text()).as_deref(), Some("    return prix * 0.80\n# ancienne règle\nfin"));
        w.press("enter", cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note").label(), Some("Comment on lines 2–4 (before) of remise.py"));
    }).unwrap();
}

#[gpui_kit::test]
fn split_quote_preserves_the_left_side_and_its_bounds(cx: &mut TestAppContext) {
    use inser_agents::compose::notes::{NoteSide, note_block, sent::split_notes};

    let b = prices(cx);
    let (from, to) = (pair_point(&b, cx, 1, 8.), pair_point(&b, cx, 2, 8.));
    cx.update_window(b.window, |_, w, cx| {
        w.drag(from, to, cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note").label(), Some("Comment on lines 2–3 (before) of remise.py"));
        w.click("diff-note-quote", cx);
    }).unwrap();
    b.frame(cx);
    b.drafts.read_with(cx, |drafts, _| {
        let notes = drafts.excerpt_set("cible").unwrap().notes().collect::<Vec<_>>();
        assert_eq!(notes.len(), 1);
        let n = notes[0];
        assert_eq!((n.side, n.first_line, n.last_line), (NoteSide::Before, 2, 3));
        assert_eq!(n.excerpt, "    return prix * 0.80\n# ancienne règle");
        assert!(n.comment.is_empty());
        assert_eq!(n.base, BASE);
        assert_eq!(n.head, POINT);
        assert!(drafts.draft("cible").text.is_empty());
        let (message, pieces) = split_notes(&format!("Relis\n\n{}", note_block(n)));
        assert_eq!(message, "Relis");
        assert_eq!(pieces.len(), 1);
        assert_eq!(pieces[0].excerpt, n.excerpt);
        assert_eq!(pieces[0].side, NoteSide::Before);
    });
}

#[gpui_kit::test]
fn quote_requires_current_lines_and_never_discards_entered_text(cx: &mut TestAppContext) {
    let b = prices(cx);
    let p = pair_point(&b, cx, 1, 458.);
    cx.update_window(b.window, |_, w, cx| {
        w.drag(p, p, cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note-quote").label(), Some("Quote code"));
        assert_eq!(w.find("diff-note-add").disabled(), Some(true));
        w.input("Pourquoi ?", cx);
        b.store.update(cx, |s, cx| {
            s.link = HarnessLink::Lost { reason: "hors ligne".into(), attempts: None };
            cx.notify();
        });
        w.render_frame(cx);
        assert_eq!(w.find("diff-note-quote").disabled(), Some(true));
        w.click("diff-note-quote", cx);
        assert!(b.drafts.read(cx).excerpt_set("cible").is_none());
        b.store.update(cx, |s, cx| { s.link = HarnessLink::Ready; cx.notify(); });
        w.render_frame(cx);
        w.click("diff-note-quote", cx);
        let n = b.drafts.read(cx).excerpt_set("cible").unwrap().notes().next().unwrap();
        assert_eq!((n.excerpt.as_str(), n.comment.as_str()), ("    return prix * 0.70", "Pourquoi ?"));
        assert!(!n.is_quote());
    }).unwrap();
}

#[gpui_kit::test]
fn split_left_whitespace_and_quotes_keep_the_original_text(cx: &mut TestAppContext) {
    let file = change("indentation.py", FileStatus::M, vec![
        line(Some(1), None, "  alpha()"),
        line(Some(2), None, "  old()"),
        line(None, Some(1), "    alpha()"),
        line(None, Some(2), "    new()"),
    ]);
    let b = bench(cx, "/r", (BASE, Some(POINT)), vec![file], (900.0, 620.0));
    b.open(cx, "indentation.py");
    b.prefs(cx, |p| { p.split = true; p.ignore_spaces = true; });
    let p = pair_point(&b, cx, 0, 120.);
    cx.update_window(b.window, |_, w, cx| {
        w.drag(p, p, cx);
        w.press("secondary-c", cx);
        assert_eq!(cx.read_from_clipboard().and_then(|i| i.text()).as_deref(), Some("  alpha()"));
        w.press("enter", cx);
        w.render_frame(cx);
    }).unwrap();
    b.store.update(cx, |s, cx| {
        let mut data = s.changes["cible"].data().unwrap().clone();
        data.files[0].lines[0].text = " alpha()".into();
        s.changes.insert("cible".into(), ChangesSlot::Ready { data });
        cx.notify();
    });
    b.frame(cx);
    cx.update_window(b.window, |_, w, cx| {
        assert!(w.try_find("diff-note-rewritten").is_some());
        w.click("diff-note-quote", cx);
        assert_eq!(b.drafts.read(cx).excerpt_set("cible").unwrap().notes().next().unwrap().excerpt, " alpha()");
    }).unwrap();
}

#[gpui_kit::test]
fn split_select_all_without_click_never_mixes_columns(cx: &mut TestAppContext) {
    let b = prices(cx);
    cx.update_window(b.window, |_, w, cx| {
        let focus = b.list.read(cx).focus.clone();
        w.focus(&focus, cx);
        w.press("secondary-a", cx);
        assert_eq!(b.list.read(cx).column, Some(inser_agents::compose::notes::NoteSide::After));
        w.press("secondary-c", cx);
        assert_eq!(cx.read_from_clipboard().and_then(|i| i.text()).as_deref(),
            Some("def remise(prix):\n    return prix * 0.70\n# nouvelle règle\n# uniquement après\nfin"));
    }).unwrap();
}

#[gpui_kit::test]
fn split_round_trip_keeps_the_chosen_context_column(cx: &mut TestAppContext) {
    let b = prices(cx);
    let p = pair_point(&b, cx, 4, 110.);
    cx.update_window(b.window, |_, w, cx| w.drag(p, p, cx)).unwrap();
    b.prefs(cx, |p| p.split = false);
    b.prefs(cx, |p| p.split = true);
    cx.update_window(b.window, |_, w, cx| {
        w.press("enter", cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note").label(), Some("Comment on line 4 (before) of remise.py"));
    }).unwrap();
}

#[gpui_kit::test]
fn split_left_context_keeps_its_original_line_number(cx: &mut TestAppContext) {
    let b = prices(cx);
    let p = pair_point(&b, cx, 4, 8.);
    cx.update_window(b.window, |_, w, cx| {
        w.drag(p, p, cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note").label(), Some("Comment on line 4 (before) of remise.py"));
        w.click("diff-note-extend-up", cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note").label(), Some("Comment on lines 3–4 (before) of remise.py"));
    }).unwrap();
}

type BlockCall = (BlockRequest, Option<oneshot::Sender<Result<LineBlock, String>>>);

/// Une source de lignes masquées dont le test donne les réponses.
#[derive(Clone, Default)]
struct Blocks(Rc<RefCell<Vec<BlockCall>>>);

impl BlockSource for Blocks {
    fn read(&self, request: BlockRequest, _: &App) -> LocalBoxFuture<'static, Result<LineBlock, String>> {
        let (tx, rx) = oneshot::channel();
        self.0.borrow_mut().push((request, Some(tx)));
        rx.map(|r| r.unwrap_or_else(|_| Err("annulé".into()))).boxed_local()
    }
}

impl Blocks {
    fn answer(&self, index: usize, total: u32) {
        let (request, tx) = {
            let mut calls = self.0.borrow_mut();
            (calls[index].0.clone(), calls[index].1.take())
        };
        let lines = (request.first..=request.last.min(total)).map(|n| format!("ligne {n}")).collect();
        let block = LineBlock { commit: request.rev, path: request.path, first: request.first, lines, total };
        let _ = tx.expect("une réponse").send(Ok(block));
    }

    fn refuse(&self, index: usize, reason: &str) {
        let tx = self.0.borrow_mut()[index].1.take();
        let _ = tx.expect("une réponse").send(Err(reason.into()));
    }
}

/// Le corps d'un relevé complet de tour, après vérification de sa provenance par le store.
/// Aucune source Git ou lecture du dossier n'est nécessaire pour retrouver le contexte.
#[gpui_kit::test]
fn dev_ins_194_intervalles_du_releve_bash_en_memoire(cx: &mut TestAppContext) {
    use inser_agents::review::diff_list::GapSource;
    use inser_agents::review::files::compare::ScopeView;

    let path = "lignes-achat.txt";
    let context = |n| line(Some(n), Some(n), &format!("ligne {n}"));
    let mut lines: Vec<_> = (1..150).map(context).collect();
    lines.push(line(Some(150), None, "10 points"));
    lines.push(line(None, Some(150), "25 points"));
    lines.extend((151..=200).map(context));
    let file = change(path, FileStatus::M, lines);
    let bound = |label: &str| Bound { label: label.into(), oid: None, ancestor_of: None };
    let turn = ScopeView {
        checkout: None, scope: DiffScope::LastTurn, repo: "/r".into(), base: bound("start"), head: bound("end"), turn: Some(3), private: true,
        files: vec![super::DiffFile::from_harness(&file)], files_omitted: 0, local: LocalSummary::default(), worktree_stamp: None,
    };
    let blocks = Blocks::default();
    cx.update(|cx| set_block_source(cx, Some(Rc::new(blocks.clone()))));
    let b = bench(cx, "/r", (BASE, None), vec![file], (600., 490.));
    b.list.update(cx, |l, cx| {
        let entry = &mut l.files[0];
        let source = GapSource::of_scope(&turn, &entry.file, None);
        assert!(turn.measured() && source.is_none());
        entry.turn = turn.measured().then(|| super::TurnContext::new(&entry.file));
        entry.body.take();
        l.set_open(0, true, cx);
        assert_eq!(l.totals(), (1, 1));
        let shown = &l.body(0, cx).shown;
        assert_eq!(shown.gaps.iter().map(|g| g.count).collect::<Vec<_>>(), [Some(146), Some(47)]);
        assert_eq!(shown.rows.len(), 8);
        assert_eq!(shown.origin, (146..154).map(Some).collect::<Vec<_>>());
        l.select_rows(path, 3, 4, cx);
    });
    b.frame(cx);
    cx.update_window(b.window, |_, w, cx| {
        assert_eq!(w.find("diff-gap:lignes-achat.txt:1").label(), Some("Show: 146 unmodified lines"));
        assert_eq!(w.find("diff-gap:lignes-achat.txt:154").label(), Some("Show: 47 unmodified lines"));
        w.click("diff-gap:lignes-achat.txt:1", cx);
    }).unwrap();
    b.frame(cx);
    b.list.read_with(cx, |l, cx| {
        let shown = &l.body(0, cx).shown;
        assert_eq!(shown.rows[0].text, "ligne 47");
        assert_eq!(shown.gaps[0].count, Some(46));
        assert_eq!(l.selection_text(cx).as_deref(), Some("10 points\n25 points"));
    });
    assert!(blocks.0.borrow().is_empty());
}

/// L'éditeur et les commentaires utilisent le relevé complet même si les lignes
/// montrées changent. La colonne avant reste distincte après un ajout.
#[gpui_kit::test]
fn dev_ins_194_remarque_et_selection_sur_le_contexte_deplie(cx: &mut TestAppContext) {
    use inser_agents::compose::notes::NoteSide;
    use inser_agents::compose::notes::shown::{Anchor, Compared};
    use inser_agents::review::files::compare::{ScopeState, ScopeView, TaskDiff};

    let path = "total.txt";
    let mut lines = vec![line(None, Some(1), "début")];
    lines.extend((1..=12).map(|n| line(Some(n), Some(n + 1), &format!("ligne {n}"))));
    lines.push(line(Some(13), None, "fin"));
    let b = bench(cx, "/r", (BASE, None), vec![change(path, FileStatus::M, lines)], (760., 780.));
    b.prefs(cx, |p| p.split = true);
    cx.update_window(b.window, |_, w, cx| {
        b.list.update(cx, |l, cx| {
            let file = l.files[0].file.clone();
            let scope = DiffScope::Turn(3);
            let bound = |label: &str| Bound { label: label.into(), oid: None, ancestor_of: None };
            let turn = ScopeView {
                checkout: None, scope: scope.clone(), repo: "/r".into(), base: bound("start"), head: bound("end"), turn: Some(3), private: true,
                files: vec![(*file).clone()], files_omitted: 0, local: LocalSummary::default(), worktree_stamp: None,
            };
            let target = super::Target { anchor: Anchor::of_scope(&turn, None).unwrap(), file: file.clone(), change: None };
            l.compare.update(cx, |d, _| {
                d.tasks.insert("cible".into(), TaskDiff { scope, state: ScopeState::Ready(turn) });
            });
            l.files[0].turn = Some(super::TurnContext::new(&file));
            l.files[0].body.take();
            l.set_open(0, true, cx);
            let shown = l.body(0, cx).shown.clone();
            assert_eq!(shown.gaps[0].count, Some(6));
            let row = shown.row_at(NoteSide::Before, 10).unwrap();
            l.note.update(cx, |n, cx| n.open(target, shown, (row, row), Some(NoteSide::Before), w, cx));
            l.sync_note(cx);
            let ix = l.row_item(0, row, cx).unwrap();
            let next = l.row_item(0, row + 1, cx).unwrap();
            l.column = Some(NoteSide::Before);
            l.selection = Some(Selection { anchor: (next, 8), head: (ix, 0) });
            l.remember(cx);
            assert_eq!(l.selection_text(cx).as_deref(), Some("ligne 10\nligne 11"));
        });
        w.render_frame(cx);
        w.input("À vérifier", cx);
        w.render_frame(cx);
        w.click("diff-gap:total.txt:5", cx);
        w.render_frame(cx);
        assert_eq!(b.list.read(cx).selection_text(cx).as_deref(), Some("ligne 10\nligne 11"));
        assert_eq!(w.find("diff-note").label(), Some("Comment on line 10 (before) of total.txt"));
        w.click("diff-note-extend-up", cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note").label(), Some("Comment on lines 9–10 (before) of total.txt"));
        w.click("diff-note-add", cx);
    }).unwrap();
    b.frame(cx);
    b.drafts.read_with(cx, |d, _| {
        let note = d.excerpt_set("cible").unwrap().notes().next().unwrap();
        assert_eq!(note.compared, Some(Compared::Turn { turn: 3 }));
        assert_eq!((note.comment.as_str(), note.excerpt.as_str()), ("À vérifier", "ligne 9\nligne 10"));
    });
    // Au retour sur le relevé replié, les deux lignes de la remarque sont visibles.
    b.list.update(cx, |l, cx| {
        let entry = &mut l.files[0];
        entry.turn = Some(super::TurnContext::new(&entry.file));
        entry.body.take();
        l.show_commented_lines();
        l.arrange(true, cx);
        let shown = &l.body(0, cx).shown;
        assert!(shown.row_at(NoteSide::Before, 9).is_some());
        assert!(shown.row_at(NoteSide::Before, 8).is_none());
        assert!(l.items.contains(&Item::Comment { file: 0, note: 0 }));
    });
}

/// Un séparateur se déplie à sa place, sans déplacer ce qui est au-dessus ; un refus se dit et se
/// retente ; la remarque ne vise que les lignes du diff.
#[gpui_kit::test]
fn les_lignes_masquees_se_deplient_sur_place(cx: &mut TestAppContext) {
    let blocks = Blocks::default();
    cx.update(|cx| set_block_source(cx, Some(Rc::new(blocks.clone()))));
    let b = bench(cx, "/r", (BASE, Some(POINT)), invoice(), (900.0, 900.0));
    b.open(cx, "src/lib/invoice.ts");
    cx.update_window(b.window, |_, w, cx| {
        assert_eq!(w.find("diff-gap:src/lib/invoice.ts:14").label(), Some("Show: 13 unmodified lines"));
        // La suite du fichier, de longueur inconnue.
        assert_eq!(w.find("diff-gap:src/lib/invoice.ts:33").label(), Some("Show: More unchanged context may be available"));
        w.click("diff-gap:src/lib/invoice.ts:14", cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-gap:src/lib/invoice.ts:14").disabled(), Some(true));
    })
    .unwrap();
    let request = blocks.0.borrow()[0].0.clone();
    assert_eq!((request.rev.as_deref().unwrap(), request.path.as_str(), request.first, request.last), (POINT, "src/lib/invoice.ts", 14, 26));
    blocks.refuse(0, "Cette révision est absente du dépôt.");
    cx.run_until_parked();
    let before = b.items(cx);
    cx.update_window(b.window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("diff-gap:src/lib/invoice.ts:14").label(), Some("13 unmodified lines · Cette révision est absente du dépôt."));
        w.click("diff-gap:src/lib/invoice.ts:14", cx);
    })
    .unwrap();
    blocks.answer(1, 34);
    cx.run_until_parked();
    b.frame(cx);
    let after = b.items(cx);
    let gap = before.iter().position(|i| *i == Item::Gap { file: 4, gap: 1 }).unwrap();
    assert_eq!(after[..gap], before[..gap]);
    assert_eq!(after.len(), before.len() + 12, "13 lignes à la place d'un séparateur");
    cx.update_window(b.window, |_, w, cx| {
        assert!(w.try_find("diff-gap:src/lib/invoice.ts:14").is_none());
        // Une ligne lue dans le dépôt se commente comme les autres.
        assert!(w.try_find("diff-comment:src/lib/invoice.ts:R20").is_some());
        assert!(w.try_find("diff-comment:src/lib/invoice.ts:R27").is_some());
        // La fin du fichier : 33 et 34, puis plus de séparateur.
        w.click("diff-gap:src/lib/invoice.ts:33", cx);
    })
    .unwrap();
    blocks.answer(2, 34);
    cx.run_until_parked();
    b.frame(cx);
    cx.update_window(b.window, |_, w, cx| {
        assert!(w.try_find("diff-gap:src/lib/invoice.ts:33").is_none() && w.try_find("diff-gap:src/lib/invoice.ts:35").is_none());
        // La plage qui franchit les lignes lues est d'un seul tenant : une note, sans relecture.
        b.list.update(cx, |l, cx| {
            let rows = &l.body(4, cx).shown.rows;
            let (from, to) = (rows.iter().position(|r| r.new == Some(13)).unwrap(), rows.iter().position(|r| r.new == Some(27)).unwrap());
            l.select_rows("src/lib/invoice.ts", from, to, cx);
        });
        w.render_frame(cx);
        w.click("diff-comment:src/lib/invoice.ts:R13", cx);
        w.render_frame(cx);
        assert_eq!(w.find("diff-note").label(), Some("Comment on lines 13–27 (after) of src/lib/invoice.ts"));
        w.input("Pourquoi ?", cx);
        w.render_frame(cx);
        w.click("diff-note-add", cx);
    })
    .unwrap();
    cx.run_until_parked();
    // Vérifiée contre le vrai diff de session, comme avant l'envoi.
    b.drafts.read_with(cx, |d, _| {
        let note = d.excerpt_set("cible").unwrap().notes().next().unwrap().clone();
        assert_eq!(note.range_label(), "lines 13–27 (after)");
        let changes = b.store.read_with(cx, |s, _| s.changes["cible"].data().unwrap().clone());
        assert_eq!(inser_agents::compose::notes::check(&note, &changes), Ok(()));
    });
}

/// Une session sur place : ses points ne sont pas dans le dépôt de l'utilisateur, ou n'existent pas
/// (Bash). Les lignes masquées viennent du fichier du dossier, tant que le diff y est encore ; sinon
/// la ligne le dit, jusqu'à la relecture.
#[gpui_kit::test]
fn les_lignes_masquees_viennent_du_dossier(cx: &mut TestAppContext) {
    use super::note_tests::{BlockingCore, gap_file, git};
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("projet");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    let text = |upper: &[u32]| -> String { (1..=30u32).map(|n| if upper.contains(&n) { format!("LIGNE {n}\n") } else { format!("ligne {n}\n") }).collect() };
    std::fs::write(repo.join("src/b.rs"), text(&[])).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "base"]);
    let core = std::sync::Arc::new(inser_core::Core::new(inser_core::Paths {
        data_dir: Some(dir.path().join("roaming")), local_data_dir: Some(dir.path().join("local")),
    }).unwrap());
    cx.update(|cx| set_block_source(cx, Some(Rc::new(BlockingCore(core)))));
    for point in [Some(POINT), None] {
        std::fs::write(repo.join("src/b.rs"), text(&[5, 25])).unwrap();
        let b = bench(cx, &repo.to_string_lossy(), (BASE, point), vec![gap_file()], (640.0, 900.0));
        let click = |cx: &mut TestAppContext, id: &'static str| {
            b.frame(cx);
            cx.update_window(b.window, |_, w, cx| w.click(id, cx)).unwrap();
            cx.run_until_parked();
            b.frame(cx);
        };
        let label = |cx: &mut TestAppContext, id: &'static str| cx.update_window(b.window, |_, w, _| w.try_find(id).and_then(|e| e.label().map(str::to_string))).unwrap();
        b.open(cx, "src/b.rs");
        b.frame(cx);
        assert_eq!(label(cx, "diff-gap:src/b.rs:7").as_deref(), Some("Show: 17 unmodified lines"));
        // Une ligne de plus en tête du fichier : tout est décalé, rien n'est montré.
        std::fs::write(repo.join("src/b.rs"), format!("neuve\n{}", text(&[5, 25]))).unwrap();
        click(cx, "diff-gap:src/b.rs:7");
        assert_eq!(label(cx, "diff-gap:src/b.rs:7").as_deref(), Some("17 unmodified lines · The file changed since this diff. Reload the changes."));
        // Le même diff, relu : le refus ne vaut plus.
        b.store.update(cx, |s, cx| {
            let data = s.changes["cible"].data().unwrap().clone();
            s.changes.insert("cible".into(), ChangesSlot::Ready { data });
            cx.notify();
        });
        cx.run_until_parked();
        b.frame(cx);
        assert_eq!(label(cx, "diff-gap:src/b.rs:7").as_deref(), Some("Show: 17 unmodified lines"));
        std::fs::write(repo.join("src/b.rs"), text(&[5, 25])).unwrap();
        click(cx, "diff-gap:src/b.rs:7");
        assert_eq!(label(cx, "diff-gap:src/b.rs:7"), None);
        // La suite du fichier : 27 à 30, puis plus rien à montrer.
        assert_eq!(label(cx, "diff-gap:src/b.rs:27").as_deref(), Some("Show: More unchanged context may be available"));
        click(cx, "diff-gap:src/b.rs:27");
        let gaps = b.items(cx).iter().filter(|i| matches!(i, Item::Gap { .. })).count();
        assert_eq!(gaps, 1, "reste le haut du fichier");
        let texts = b.list.read_with(cx, |l, cx| l.body(0, cx).shown.rows.iter().filter(|r| r.new.is_some()).map(|r| r.text.clone()).collect::<Vec<_>>());
        assert_eq!(texts.last().map(String::as_str), Some("ligne 30"));
        assert!(texts.iter().any(|text| text == "ligne 15"));
    }
}

/// Chaque portée reçoit des remarques : la note dit laquelle, se montre sous sa ligne dans cette portée
/// et pas dans les autres. En local, le même fichier indexé et modifié garde les siennes de chaque côté.
#[gpui_kit::test]
fn une_remarque_dans_chaque_portee(cx: &mut TestAppContext) {
    use inser_agents::compose::notes::shown::Compared;
    let held = Held::default();
    let b = bench(cx, "/r", (BASE, None), invoice(), (640.0, 900.0));
    let line = [(None, Some(1), "neuf")];
    let choose = |cx: &mut TestAppContext, index: usize, scope: DiffScope| {
        cx.update(|cx| DiffCompare::global(cx).update(cx, |d, cx| d.choose("cible", scope.clone(), cx).detach()));
        cx.run_until_parked();
        let files = if scope == DiffScope::Local {
            vec![compared("a.rs", Part::Staged, ChangeStatus::Modified, &line), compared("a.rs", Part::Unstaged, ChangeStatus::Modified, &line)]
        } else {
            vec![compared("a.rs", Part::Commits, ChangeStatus::Modified, &line)]
        };
        held.answer(index, files);
        cx.run_until_parked();
    };
    cx.update(|cx| DiffCompare::global(cx).update(cx, |d, cx| d.set_source(Some(Rc::new(held.clone())), cx)));
    let comment = |cx: &mut TestAppContext, id: &'static str, text: &str| {
        b.frame(cx);
        cx.update_window(b.window, |_, w, cx| {
            w.click(id, cx);
            w.render_frame(cx);
            w.input(text, cx);
            w.render_frame(cx);
            w.click("diff-note-add", cx);
        })
        .unwrap();
        cx.run_until_parked();
        b.frame(cx);
    };
    let shown = |cx: &mut TestAppContext| -> Vec<String> {
        b.frame(cx);
        cx.update_window(b.window, |_, w, _| (1..=4).map(|n| format!("n{n}")).filter(|id| w.try_find(format!("diff-draft-comment:{id}")).is_some()).collect()).unwrap()
    };
    choose(cx, 0, DiffScope::Branch("main".into()));
    b.open(cx, "a.rs");
    comment(cx, "diff-comment:a.rs:R1", "Branche");
    assert_eq!(shown(cx), ["n1"]);
    choose(cx, 1, DiffScope::Commit("abcdef0123".into()));
    comment(cx, "diff-comment:a.rs:R1", "Commit");
    assert_eq!(shown(cx), ["n2"]);
    choose(cx, 2, DiffScope::Local);
    comment(cx, "diff-comment:staged:a.rs:R1", "Indexé");
    comment(cx, "diff-comment:unstaged:a.rs:R1", "Modifié");
    assert_eq!(shown(cx), ["n3", "n4"]);
    let kept = b.drafts.read_with(cx, |d, _| d.excerpt_set("cible").unwrap().notes().map(|n| (n.comment.clone(), n.compared.clone().unwrap())).collect::<Vec<_>>());
    assert_eq!(kept, [
        ("Branche".to_string(), Compared::Branch { name: "main".into() }),
        ("Commit".to_string(), Compared::Commit { id: "abcdef0123".into() }),
        ("Indexé".to_string(), Compared::Staged),
        ("Modifié".to_string(), Compared::Unstaged),
    ]);
}

/// Un refus se lit en entier, même dans une liste étroite : sous le décompte, sur autant de lignes qu'il
/// faut, sans pousser hors de la liste.
#[gpui_kit::test]
fn un_refus_de_depliage_se_lit_en_entier(cx: &mut TestAppContext) {
    let blocks = Blocks::default();
    cx.update(|cx| set_block_source(cx, Some(Rc::new(blocks.clone()))));
    let b = bench(cx, "/r", (BASE, Some(POINT)), invoice(), (260.0, 900.0));
    b.open(cx, "src/lib/invoice.ts");
    b.frame(cx);
    cx.update_window(b.window, |_, w, cx| w.click("diff-gap:src/lib/invoice.ts:14", cx)).unwrap();
    let reason = "The file changed since this diff. Reload the changes.";
    blocks.refuse(0, reason);
    cx.run_until_parked();
    b.frame(cx);
    b.frame(cx);
    cx.update_window(b.window, |_, w, _| {
        let (row, told) = (w.find("diff-gap:src/lib/invoice.ts:14").bounds(), w.find("diff-gap-refusal:src/lib/invoice.ts:14"));
        assert_eq!(told.label(), Some(reason));
        assert!(told.bounds().size.height >= px(32.0), "deux lignes au moins : {:?}", told.bounds());
        assert!(told.bounds().right() <= px(260.0) && told.bounds().bottom() <= row.bottom());
        assert!(w.find("diff-comment:src/lib/invoice.ts:R27").bounds().top() >= row.bottom(), "la ligne suivante descend");
        assert_eq!(w.find("diff-gap:src/lib/invoice.ts:1").bounds().size.height, px(GAP_HEIGHT), "les autres gardent leur hauteur");
    })
    .unwrap();
}

/// Entre deux anciens points de la session, ses lignes masquées ne se lisent nulle part : elles sont
/// comptées, sans bouton, avec la raison ; et rien ne promet une suite.
#[gpui_kit::test]
fn un_ancien_tour_ne_promet_pas_de_depliage(cx: &mut TestAppContext) {
    let blocks = Blocks::default();
    let held = Held::default();
    cx.update(|cx| set_block_source(cx, Some(Rc::new(blocks.clone()))));
    let b = bench(cx, "/r", (BASE, Some("2222222cccccccccccccccccccccccccccccccccc")), invoice(), (640.0, 700.0));
    cx.update(|cx| DiffCompare::global(cx).update(cx, |d, cx| {
        d.set_source(Some(Rc::new(held.clone())), cx);
        d.choose("cible", DiffScope::Branch("main".into()), cx).detach();
    }));
    cx.run_until_parked();
    let lines = [(Some(8), Some(8), "h"), (Some(9), None, "i"), (Some(10), Some(9), "j")];
    held.answer_from(0, vec![compared("a.rs", Part::Commits, ChangeStatus::Modified, &lines)], true);
    cx.run_until_parked();
    b.open(cx, "a.rs");
    b.frame(cx);
    assert_eq!(b.items(cx).iter().filter(|i| matches!(i, Item::Gap { .. })).count(), 1);
    cx.update_window(b.window, |_, w, cx| {
        assert_eq!(w.find("diff-gap:a.rs:1").label(), Some("7 unmodified lines"));
        w.click("diff-gap:a.rs:1", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(blocks.0.borrow().is_empty(), "aucune lecture");
}

type Call = (Scope, u64, Option<oneshot::Sender<Result<Comparison, String>>>);

/// Une source de comparaisons dont le test donne les réponses.
#[derive(Clone, Default)]
struct Held(Rc<RefCell<Vec<Call>>>);

impl CompareSource for Held {
    fn compare(&self, _repo: String, scope: Scope, generation: u64, _cx: &App) -> LocalBoxFuture<'static, Result<Comparison, String>> {
        let (tx, rx) = oneshot::channel();
        self.0.borrow_mut().push((scope, generation, Some(tx)));
        rx.map(|r| r.unwrap_or_else(|_| Err("annulé".into()))).boxed_local()
    }
}

impl Held {
    fn answer(&self, index: usize, files: Vec<ComparedFile>) {
        self.answer_from(index, files, false);
    }

    /// `private` : entre deux points gardés par le harness.
    fn answer_from(&self, index: usize, files: Vec<ComparedFile>, private: bool) {
        let (scope, generation, tx) = {
            let mut calls = self.0.borrow_mut();
            (calls[index].0.clone(), calls[index].1, calls[index].2.take())
        };
        let bound = |oid: Option<&str>| Bound { label: "x".into(), oid: oid.map(Into::into), ancestor_of: None };
        let local = scope == Scope::Local;
        let answer = Comparison {
            repo: "/r".into(), scope, generation, base: bound(Some(BASE)), head: bound((!local).then_some(POINT)), files, files_omitted: 0,
            local: LocalSummary::default(), worktree_stamp: None, private,
        };
        let _ = tx.expect("une réponse").send(Ok(answer));
    }
}

fn compared(path: &str, part: Part, status: ChangeStatus, lines: &[(Option<u32>, Option<u32>, &str)]) -> ComparedFile {
    let lines = lines.iter().map(|(old, new, text)| ComparedLine { old: *old, new: *new, text: (*text).into() }).collect();
    ComparedFile { part, status, path: path.into(), old_path: None, binary: false, lines, omitted: None, whole: None, repository: false }
}

/// Quand l'arbre prend toute la place permise, entre le chevron et le bouton de copie il doit
/// encore rester la place du nom « fin.rs », même devant un compteur à quatre chiffres.
#[gpui_kit::test]
fn le_nom_d_un_chemin_long_garde_sa_place_dans_l_en_tete(cx: &mut TestAppContext) {
    let path = format!("{}fin.rs", "dossier/".repeat(12));
    let mut file = change(&path, FileStatus::A, vec![]);
    file.add = 6_000;
    let b = bench(cx, "/r", (BASE, Some(POINT)), vec![file], (160.0, 400.0));
    b.frame(cx);
    cx.update_window(b.window, |_, w, _| {
        let button = w.find(format!("diff-file-copy:{path}")).bounds();
        let list = w.find("diff-list").bounds();
        let title = w.find(format!("diff-file-path:{path}")).bounds();
        assert!(title.size.width >= px(42.0) && title.right() <= button.left(), "{title:?} dans {list:?}");
        assert!(button.right() <= list.right() - px(44.0), "{button:?} dans {list:?}");
    }).unwrap();
}

/// Le nom fourni par Git peut encore finir par une barre. Il se montre et se copie sans cette
/// barre, même quand les métadonnées ne précisent pas qu'il s'agit d'un dépôt.
#[gpui_kit::test]
fn un_chemin_avec_barre_designe_une_seule_entree(cx: &mut TestAppContext) {
    let b = bench(cx, "/r", (BASE, Some(POINT)), vec![], (360.0, 400.0));
    let held = Held::default();
    let compare = cx.update(DiffCompare::global);
    compare.update(cx, |d, cx| d.set_source(Some(Rc::new(held.clone())), cx));
    compare.update(cx, |d, cx| d.choose("cible", DiffScope::Local, cx)).detach();
    cx.run_until_parked();
    held.answer(0, vec![compared("lib/module/", Part::Untracked, ChangeStatus::Untracked, &[])]);
    cx.run_until_parked();
    b.frame(cx);
    assert_eq!(b.items(cx), [Item::Header { file: 0 }]);
    b.list.read_with(cx, |list, _| {
        let files = list.summaries();
        assert_eq!((files[0].key.path.as_str(), files[0].repository), ("lib/module", true));
    });
    b.open(cx, "lib/module");
    cx.update_window(b.window, |_, w, _| {
        assert_eq!(w.find("diff-file-copy:untracked:lib/module").label(), Some("Copy path: lib/module"));
        assert_eq!(w.find("diff-detail:untracked:lib/module").label(), Some("Git repository. Its files aren’t shown here."));
    }).unwrap();
}

/// Une autre portée remplace la liste ; une réponse tardive n'y revient pas ; les remarques restent
/// au diff de session ; un même chemin garde son dépliage ; « Non commité » distingue ses parties.
#[gpui_kit::test]
fn la_portee_change_la_liste(cx: &mut TestAppContext) {
    let b = bench(cx, "/r", (BASE, Some(POINT)), invoice(), (640.0, 700.0));
    let held = Held::default();
    let compare = cx.update(DiffCompare::global);
    compare.update(cx, |d, cx| d.set_source(Some(Rc::new(held.clone())), cx));
    b.open(cx, "src/lib/invoice.ts");
    cx.update_window(b.window, |_, w, cx| {
        w.click("diff-comment:src/lib/invoice.ts:R10", cx);
        w.input("Ma remarque", cx);
    })
    .unwrap();
    let choose = |scope, cx: &mut TestAppContext| {
        compare.update(cx, |d, cx| d.choose("cible", scope, cx)).detach();
        cx.run_until_parked();
    };
    choose(DiffScope::Branch("main".into()), cx);
    choose(DiffScope::Local, cx);
    // Pendant la lecture, rien de l'ancienne portée ne reste sous le nouveau nom.
    assert!(b.list.read_with(cx, |l, _| l.is_empty()));
    held.answer(1, vec![
        compared("src/lib/invoice.ts", Part::Staged, ChangeStatus::Modified, &[(Some(1), None, "a"), (None, Some(1), "b")]),
        compared("src/lib/invoice.ts", Part::Unstaged, ChangeStatus::Modified, &[(Some(5), None, "c"), (None, Some(5), "d")]),
        compared("neuf.txt", Part::Untracked, ChangeStatus::Untracked, &[(None, Some(1), "un"), (None, Some(2), "deux")]),
        compared("vide.txt", Part::Untracked, ChangeStatus::Untracked, &[]),
        ComparedFile { omitted: Some(Omitted::NotFile), ..compared("lien.txt", Part::Untracked, ChangeStatus::Untracked, &[]) },
        ComparedFile {
            omitted: Some(Omitted::TotalLimit),
            whole: Some(Whole { lines: 9, added: 4, removed: 2 }),
            ..compared("gros.txt", Part::Unstaged, ChangeStatus::Modified, &[])
        },
        ComparedFile {
            omitted: Some(Omitted::FileLimit),
            whole: Some(Whole { lines: 6_000, added: 6_000, removed: 0 }),
            ..compared("long.txt", Part::Untracked, ChangeStatus::Untracked, &[(None, Some(1), "x"), (None, Some(2), "x")])
        },
    ]);
    held.answer(0, vec![compared("obsolete.rs", Part::Commits, ChangeStatus::Added, &[])]);
    cx.run_until_parked();
    b.frame(cx);
    cx.update_window(b.window, |_, w, cx| {
        assert_eq!(w.find("diff-file:staged:src/lib/invoice.ts").label(), Some("Staged · src/lib/invoice.ts, modified, +1 −1"));
        assert_eq!(w.find("diff-file:unstaged:src/lib/invoice.ts").label(), Some("Modified · src/lib/invoice.ts, modified, +1 −1"));
        assert_eq!(w.find("diff-file:untracked:neuf.txt").label(), Some("Untracked · neuf.txt, untracked, +2 −0"));
        // Coupé ou sans aucune ligne montrée, un fichier annonce toutes les siennes.
        assert_eq!(w.find("diff-file:untracked:long.txt").label(), Some("Untracked · long.txt, untracked, +6000 −0"));
        assert_eq!(w.find("diff-file:unstaged:gros.txt").label(), Some("Modified · gros.txt, modified, +4 −2"));
        assert!(w.try_find("diff-file:obsolete.rs").is_none());
        assert!(w.try_find("diff-comment:src/lib/invoice.ts:R1").is_none(), "pas de remarque hors du diff de session");
        assert!(w.try_find("diff-note").is_none());
        for id in ["diff-file:untracked:neuf.txt", "diff-file:untracked:vide.txt", "diff-file:untracked:lien.txt", "diff-file:unstaged:gros.txt", "diff-file:untracked:long.txt"] {
            w.click(id, cx);
            w.render_frame(cx);
        }
        // Un nouveau fichier montre ses lignes, commentables ; vide ou lien, il le dit.
        assert!(w.try_find("diff-detail:untracked:neuf.txt").is_none() && w.try_find("diff-comment:untracked:neuf.txt:R2").is_some());
        assert_eq!(w.find("diff-detail:untracked:vide.txt").label(), Some("Empty file."));
        assert_eq!(w.find("diff-detail:untracked:lien.txt").label(), Some("Lines not shown: this is a link, a folder or a special file, never opened here."));
        assert_eq!(w.find("diff-detail:unstaged:gros.txt").label(), Some("Lines not shown: the comparison limit was reached."));
        assert_eq!(w.find("diff-detail:untracked:long.txt").label(), Some("First 2 of 6,000 lines shown."));
    })
    .unwrap();
    b.list.read_with(cx, |l, cx| assert_eq!((l.totals(), l.uncounted(cx)), ((6_008, 4), false)));
    // Déplié dans le diff de session, le chemin l'est encore ici, dans ses deux parties.
    b.list.read_with(cx, |l, _| assert_eq!((l.is_open(0), l.is_open(1)), (true, true)));
    // La remarque fermée par le changement de portée est offerte, pas perdue.
    cx.update(|cx| {
        let toasts = inser_agents::toasts::ToastsStore::global(cx);
        assert!(toasts.read(cx).items().iter().any(|t| t.text.contains("src/lib/invoice.ts:10 (after)")));
    });
    // Le fil demande un fichier absent d'ici : retour au diff de session, sur lui.
    b.list.update(cx, |l, cx| l.reveal_file("src/lib/old.ts", cx));
    cx.run_until_parked();
    b.frame(cx);
    b.list.read_with(cx, |l, _| {
        assert_eq!(l.source.as_ref().unwrap().scope, DiffScope::Session);
        assert!(l.is_open(5));
    });
}

/// Une relecture identique ne referme rien et ne perd pas la place ; un seul fichier changé non plus.
#[gpui_kit::test]
fn une_relecture_garde_la_place_et_le_depliage(cx: &mut TestAppContext) {
    let long = |path: &str, text: &str| change(path, FileStatus::A, (1..=100).map(|n| line(None, Some(n), &format!("{text} {n}"))).collect());
    let b = bench(cx, "/r", (BASE, Some(POINT)), vec![long("a.rs", "a"), long("b.rs", "b")], (540.0, 400.0));
    b.open(cx, "a.rs");
    b.open(cx, "b.rs");
    b.list.update(cx, |l, cx| {
        let ix = l.items.iter().position(|i| *i == Item::Line { file: 1, row: 30 }).unwrap();
        l.list.scroll_to(ListOffset { item_ix: ix, offset_in_item: px(3.0) });
        cx.notify();
    });
    b.frame(cx);
    let top = |cx: &mut TestAppContext| b.list.read_with(cx, |l, _| l.items[l.list.logical_scroll_top().item_ix]);
    assert_eq!(top(cx), Item::Line { file: 1, row: 30 });
    let replace = |files: Vec<FileChange>, cx: &mut TestAppContext| {
        b.store.update(cx, |s, cx| {
            let mut data = s.changes["cible"].data().unwrap().clone();
            data.files = files;
            s.changes.insert("cible".into(), ChangesSlot::Ready { data });
            cx.notify();
        });
        cx.run_until_parked();
        b.frame(cx);
    };
    replace(vec![long("a.rs", "a"), long("b.rs", "b")], cx);
    assert_eq!(top(cx), Item::Line { file: 1, row: 30 });
    // Un fichier de plus au-dessus et « a.rs » récrit : la même ligne de « b.rs » reste en haut.
    replace(vec![long("0.rs", "zéro"), change("a.rs", FileStatus::A, vec![line(None, Some(1), "court")]), long("b.rs", "b")], cx);
    assert_eq!(top(cx), Item::Line { file: 2, row: 30 });
    b.list.read_with(cx, |l, _| assert_eq!((l.is_open(0), l.is_open(1), l.is_open(2)), (false, true, true)));
}

/// Le fichier du haut de la vue change pendant une relecture : la même ligne y reste, à son nouveau numéro,
/// y compris derrière un séparateur ; les lignes dépliées aussi. Parti du diff, il laisse la place au suivant.
#[gpui_kit::test]
fn une_relecture_suit_les_lignes_d_un_fichier_change(cx: &mut TestAppContext) {
    // Trente lignes ajoutées par paquet, à partir de `at` ; soixante lignes masquées entre les deux paquets.
    let hunk = |old: i64, new: i64, name: &str| -> Vec<DiffLine> {
        let mut lines = vec![line(Some(old), Some(new), &format!("avant {name}"))];
        lines.extend((1..=30).map(|k| line(None, Some(new + k), &format!("{name} {k}"))));
        lines.push(line(Some(old + 1), Some(new + 31), &format!("après {name}")));
        lines
    };
    let long = |shift: i64| {
        let mut lines: Vec<DiffLine> = (1..=shift).map(|n| line(None, Some(n), "de plus")).collect();
        lines.extend(hunk(1, 1 + shift, "un"));
        lines.extend(hunk(63, 93 + shift, "deux"));
        lines.extend(hunk(120, 180 + shift, "trois"));
        change("a.rs", FileStatus::M, lines)
    };
    let short = || change("b.rs", FileStatus::A, (1..=60).map(|n| line(None, Some(n), &format!("b {n}"))).collect());
    let lines = Blocks::default();
    cx.update(|cx| set_block_source(cx, Some(Rc::new(lines.clone()))));
    let b = bench(cx, "/r", (BASE, Some(POINT)), vec![long(0), short()], (540.0, 300.0));
    b.open(cx, "a.rs");
    b.open(cx, "b.rs");
    let replace = |files: Vec<FileChange>, cx: &mut TestAppContext| {
        b.store.update(cx, |s, cx| {
            let mut data = s.changes["cible"].data().unwrap().clone();
            data.files = files;
            s.changes.insert("cible".into(), ChangesSlot::Ready { data });
            cx.notify();
        });
        cx.run_until_parked();
        b.frame(cx);
    };
    let to = |item: Item, offset: f32, cx: &mut TestAppContext| {
        b.list.update(cx, |l, cx| {
            let item_ix = l.items.iter().position(|i| *i == item).unwrap_or_else(|| panic!("{item:?} absent"));
            l.list.scroll_to(ListOffset { item_ix, offset_in_item: px(offset) });
            cx.notify();
        });
        b.frame(cx);
    };
    // Le texte en haut de la vue, ou l'élément qui n'en a pas, et de combien il dépasse.
    let top = |cx: &mut TestAppContext| b.list.read_with(cx, |l, cx| {
        let at = l.list.logical_scroll_top();
        (l.text_of(at.item_ix, cx).unwrap_or_else(|| format!("{:?}", l.items[at.item_ix])), f32::from(at.offset_in_item))
    });
    // Le premier séparateur est déplié ; le second, en haut de la vue, reste fermé.
    cx.update_window(b.window, |_, w, cx| {
        w.render_frame(cx);
        b.list.update(cx, |l, cx| l.expand(0, 0, cx));
    })
    .unwrap();
    cx.run_until_parked();
    lines.answer(0, 400);
    cx.run_until_parked();
    b.frame(cx);
    let count = |cx: &mut TestAppContext| b.items(cx).iter().filter(|i| matches!(i, Item::Line { file: 0, .. })).count();
    assert_eq!(count(cx), 3 * 32 + 60);

    let row = b.list.read_with(cx, |l, cx| l.body(0, cx).shown.rows.iter().position(|r| r.text == "deux 7").unwrap());
    to(Item::Line { file: 0, row }, 5.0, cx);
    assert_eq!(top(cx), ("deux 7".into(), 5.0));
    replace(vec![long(4), short()], cx);
    assert_eq!(top(cx), ("deux 7".into(), 5.0), "quatre lignes plus bas, la même en haut");
    assert_eq!(count(cx), 4 + 3 * 32 + 60, "toujours dépliées");
    to(Item::Gap { file: 0, gap: 0 }, 8.0, cx);
    replace(vec![long(0), short()], cx);
    assert_eq!(top(cx), ("Gap { file: 0, gap: 0 }".into(), 8.0));
    // L'agent a défait « a.rs ».
    replace(vec![short()], cx);
    assert_eq!(top(cx), ("Header { file: 0 }".into(), 0.0));
    // Puis il le refait : « b.rs », en haut, ne bouge pas.
    to(Item::Line { file: 0, row: 40 }, 3.0, cx);
    replace(vec![long(0), short()], cx);
    assert_eq!(top(cx), ("b 41".into(), 3.0));
}

/// 60 000 lignes en 40 fichiers dépliés : seules les lignes en vue sont montées, à l'ouverture comme
/// en défilant. Les durées mesurées sont imprimées (`--nocapture`).
#[gpui_kit::test]
fn un_gros_diff_ne_monte_que_ce_qui_se_voit(cx: &mut TestAppContext) {
    let files: Vec<FileChange> = (0..40)
        .map(|f| {
            let lines = (1..=1_500).map(|n| line(None, Some(n), &format!("    let total_{n} = compute(value, {n}, \"étape {n}\"); // {f}"))).collect();
            change(&format!("src/module_{f:02}.rs"), FileStatus::A, lines)
        })
        .collect();
    let start = Instant::now();
    let b = bench(cx, "/r", (BASE, Some(POINT)), files, (540.0, 900.0));
    b.frame(cx);
    let listed = start.elapsed();
    let start = Instant::now();
    b.list.update(cx, |l, cx| l.toggle_all(cx));
    let arranged = start.elapsed();
    assert_eq!(b.items(cx).len(), 40 * 1_502);
    let start = Instant::now();
    cx.update_window(b.window, |_, w, cx| w.render_frame(cx)).unwrap();
    let first = start.elapsed();
    let mounted = b.list.read_with(cx, |l, _| l.painted.borrow().len());
    assert!((20..=90).contains(&mounted), "{mounted} lignes montées");
    // Défiler à travers les fichiers, molette après molette.
    let mut frames = Vec::new();
    for _ in 0..60 {
        let start = Instant::now();
        cx.update_window(b.window, |_, w, cx| w.scroll("diff-list", ScrollDelta::Pixels(point(px(0.0), px(-700.0))), cx)).unwrap();
        frames.push(start.elapsed());
    }
    let top = b.list.read_with(cx, |l, _| l.list.logical_scroll_top().item_ix);
    assert!(top > 1_000, "la molette avance : {top}");
    // Un saut au milieu de la liste : la hauteur supposée place tout de suite la vue.
    b.list.update(cx, |l, cx| {
        let middle = l.headers[20];
        l.list.scroll_to(ListOffset { item_ix: middle + 700, offset_in_item: px(0.0) });
        cx.notify();
    });
    let start = Instant::now();
    cx.update_window(b.window, |_, w, cx| w.render_frame(cx)).unwrap();
    let jump = start.elapsed();
    frames.sort();
    let (median, worst) = (frames[frames.len() / 2], frames[frames.len() - 1]);
    println!(
        "60 000 lignes : liste {listed:?}, tout déplier {arranged:?}, première image {first:?}, défilement médian {median:?} et pire {worst:?}, saut {jump:?}"
    );
    assert!(median < Duration::from_millis(250), "défilement : {median:?}");
}
