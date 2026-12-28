//! Les puces d'un message envoyé dans la vraie vue du message : ouverture, clavier, recherche, copie, retour
//! au champ de saisie, et tout ce qui reste en texte.

use std::cell::Cell;
use std::collections::HashSet;
use std::time::Duration;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, Context, Entity, Render, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::named::NamedTurns;
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, PermissionMode, Placement, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::{AgentsStore, NewTask};
use inser_agents::thread::find::find_blocks;
use inser_agents::thread::rows::{Row, UserRow};
use inser_core::i18n::{Language, with_language};

use super::super::user_message;
use super::*;
use crate::widgets::chat_markdown::FindMark;

const ONE: &str = "Review note on src/calculs.py, line 21 (after side of the unstaged changes index..working tree):\n```\n    return x * 18\n```\nPourquoi 18 ?";
const TWO: &str = "Review note on src/calculs.py, lines 24-26 (before side of the session diff 0000000aaa..1111111bbb):\n```\nun\ndeux\ntrois\n```\nEncore utile ?";

struct View {
    row: UserRow,
    /// Où est le message dans la fenêtre.
    top: f32,
    find: Option<Rc<FindEnv>>,
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let env = RowEnv {
            th: ThreadTheme::get(cx), task_id: "a".into(), open: Rc::new(HashSet::new()), toggle: Rc::new(|_, _| {}), now: 0, find: self.find.clone(),
        };
        let message = user_message(&self.row, &env, window, cx);
        let outside = div().id("outside").absolute().top_0().left_0().size(px(20.0)).test_support();
        div().relative().size_full().pt(px(self.top)).px(px(12.0)).child(outside).child(message)
    }
}

fn open(text: &str, cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<View>) {
    let row = UserRow { id: "7:0".into(), ts: 0, text: text.into(), quoted: None, origin: None };
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
        if AgentsStore::try_global(cx).is_none() {
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store);
        }
        let bounds = WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(640.0), px(560.0)) });
        gpui_kit::open_window(WindowOptions { window_bounds: Some(bounds), ..Default::default() }, cx, |_, cx| cx.new(|_| View { row, top: 300.0, find: None })).unwrap()
    })
}

fn chip_id(i: usize) -> SharedString {
    format!("sent-note-chip-7:0-{i}").into()
}

fn frame<R>(window: AnyWindowHandle, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
    let out = cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        f(w, cx)
    });
    cx.run_until_parked();
    out.unwrap()
}

fn label(window: AnyWindowHandle, id: impl Into<SharedString>, cx: &mut TestAppContext) -> Option<String> {
    let id: SharedString = id.into();
    frame(window, cx, |w, _| w.try_find(id).and_then(|e| e.label().map(str::to_string)))
}

/// Une puce par remarque sous le texte, sans bloc brut ; la fiche s'ouvre au clic ou au clavier, Échap la
/// ferme et rend le focus à la puce ; en anglais et en français.
#[gpui_kit::test]
fn une_puce_par_remarque_et_sa_fiche(cx: &mut TestAppContext) {
    let (window, view) = open(&format!("Corrige.\n\n{ONE}\n\n{TWO}"), cx);
    assert_eq!(label(window, "user-msg-7:0", cx).as_deref(), Some("User message: Corrige."));
    assert_eq!(label(window, chip_id(0), cx).as_deref(), Some("Review comment, calculs.py L21. Show details"));
    assert_eq!(label(window, chip_id(1), cx).as_deref(), Some("Review comment, calculs.py L24–26 (before). Show details"));
    with_language(Language::French, || {
        assert_eq!(label(window, chip_id(1), cx).as_deref(), Some("Commentaire de revue, calculs.py L24–26 (avant). Afficher les détails"));
    });
    frame(window, cx, |w, cx| {
        let (message, a, b) = (w.find("user-msg-7:0").bounds(), w.find(chip_id(0)).bounds(), w.find(chip_id(1)).bounds());
        assert!(a.top() > message.top() + px(20.0) && a.top() == b.top() && b.left() == a.right() + px(6.0), "sous le texte, côte à côte");
        assert!(w.try_find("sent-note").is_none());
        w.click(chip_id(0), cx);
    });
    frame(window, cx, |w, _| {
        let (card, chip) = (w.find("sent-note").bounds(), w.find(chip_id(0)).bounds());
        assert_eq!(card.size.width, px(384.0));
        // Au-dessus de la puce, centrée sur elle.
        assert!(card.bottom() == chip.top() - px(4.0) && (card.center().x - chip.center().x).abs() < px(1.0), "{card:?} {chip:?}");
        assert_eq!(w.find("sent-note").label(), Some("Review comment, calculs.py L21"));
    });
    // Dans la moitié haute de la fenêtre, dessous.
    view.update(cx, |v, cx| {
        v.top = 20.0;
        cx.notify();
    });
    frame(window, cx, |_, _| {});
    frame(window, cx, |w, _| assert_eq!(w.find("sent-note").bounds().top(), w.find(chip_id(0)).bounds().bottom() + px(4.0)));
    for (id, text) in [("path", "src/calculs.py"), ("place", "Uncommitted · line 21 (after)"), ("comment", "Pourquoi 18 ?"), ("excerpt", "    return x * 18")] {
        assert_eq!(label(window, format!("sent-note-{id}"), cx).as_deref(), Some(text));
    }
    with_language(Language::French, || assert_eq!(label(window, "sent-note-place", cx).as_deref(), Some("Non commité · ligne 21 (après)")));
    frame(window, cx, |w, cx| w.press("escape", cx));
    frame(window, cx, |w, cx| {
        assert!(w.try_find("sent-note").is_none());
        assert_eq!(w.find(chip_id(0)).focused(), Some(true), "le focus revient à la puce");
        // Au clavier : la suivante, ouverte par Entrée.
        w.press("tab", cx);
        assert_eq!(w.find(chip_id(1)).focused(), Some(true));
        w.press("enter", cx);
    });
    assert_eq!(label(window, "sent-note-place", cx).as_deref(), Some("Session · lines 24–26 (before)"));
    // Un second clic sur la puce la referme ; un clic ailleurs aussi.
    frame(window, cx, |w, cx| w.click(chip_id(1), cx));
    assert_eq!(label(window, "sent-note", cx), None);
    frame(window, cx, |w, cx| w.click(chip_id(1), cx));
    frame(window, cx, |w, cx| w.click("outside", cx));
    assert_eq!(label(window, "sent-note", cx), None);
}

/// « Copier le message » rend le texte envoyé, au caractère près. Un message fait de remarques seules se
/// nomme par elles.
#[gpui_kit::test]
fn la_copie_rend_tout(cx: &mut TestAppContext) {
    let (window, view) = open(&format!("Corrige.\n\n{ONE}"), cx);
    frame(window, cx, |w, cx| w.click(SharedString::from("user-copy-7:0"), cx));
    assert_eq!(cx.update(|cx| cx.read_from_clipboard().and_then(|c| c.text())), Some(format!("Corrige.\n\n{ONE}")));
    view.update(cx, |v, cx| {
        v.row.text = format!("{ONE}\n\n{TWO}");
        cx.notify();
    });
    assert_eq!(label(window, "user-msg-7:0", cx).as_deref(), Some("User message: calculs.py L21, calculs.py L24–26 (before)"));
}

/// Un bloc qu'on ne peut pas isoler avec certitude reste dans le message, en entier.
#[gpui_kit::test]
fn un_bloc_douteux_reste_en_texte(cx: &mut TestAppContext) {
    let text = format!("Corrige.\n\n{ONE}\n\nEt ajoute un test.");
    let (window, _) = open(&text, cx);
    assert_eq!(label(window, "user-msg-7:0", cx), Some(format!("User message: {text}")));
    assert_eq!(label(window, chip_id(0), cx), None);
}

/// Une occurrence de la recherche dans une remarque ouvre sa fiche dans le message, la surligne au bon
/// endroit, sans fiche flottante ni prise de focus.
#[gpui_kit::test]
fn la_recherche_ouvre_la_remarque_sur_place(cx: &mut TestAppContext) {
    let (window, view) = open(&format!("Corrige return.\n\n{ONE}\n\n{TWO}"), cx);
    let show = |query: &str, at: usize, cx: &mut TestAppContext| {
        let rows = [Row::User(view.read_with(cx, |v, _| v.row.clone()))];
        let blocks = find_blocks(&rows, query, false);
        let hit = inser_agents::thread::find::hit_at(&blocks, at).unwrap_or_else(|| panic!("{query} : {blocks:?}"));
        let (key, ordinal) = (hit.block.key.clone(), hit.ordinal);
        view.update(cx, |v, cx| {
            let mark = FindMark { query: query.to_string().into(), ordinal, serial: at as u64 + 1 };
            v.find = Some(Rc::new(FindEnv { key: key.clone(), mark, pending: Rc::new(Cell::new(true)) }));
            cx.notify();
        });
        key
    };
    assert_eq!(show("return", 0, cx), "user:7:0");
    assert_eq!(label(window, "sent-note-excerpt", cx), None);
    // Le commentaire, puis l'extrait.
    assert_eq!(show("18", 0, cx), "note0:7:0");
    assert_eq!(label(window, "sent-note-comment", cx).as_deref(), Some("Pourquoi 18 ?"));
    assert_eq!(show("return", 1, cx), "note0:7:0");
    assert_eq!(show("trois", 0, cx), "note1:7:0");
    assert_eq!(label(window, "sent-note-excerpt", cx).as_deref(), Some("un\ndeux\ntrois"));
    frame(window, cx, |w, cx| {
        assert!(w.try_find("sent-note").is_none(), "pas de fiche flottante");
        assert!(w.focused(cx).is_none(), "le focus reste à la recherche");
    });
}

/// « Annuler ce message » remet au champ de saisie le texte entier, remarques comprises.
#[gpui_kit::test]
async fn annuler_rend_les_remarques_au_champ(cx: &mut TestAppContext) {
    let mock = MockHarness::new(MockOptions::instant());
    let _named = NamedTurns::install(&mock);
    let store = cx.update(|cx| {
        gpui_kit::init(cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        crate::init(cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link_retry_ms = 0;
            s.liveness_ms = None;
            s
        });
        AgentsStore::set_global(cx, store.clone());
        store
    });
    let settle = |cx: &mut TestAppContext| {
        for _ in 0..20 {
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_millis(5));
            cx.run_until_parked();
            mock.settle();
            cx.run_until_parked();
        }
    };
    let connect = store.update(cx, |s, cx| s.connect(cx));
    settle(cx);
    connect.await;
    settle(cx);
    let message = format!("Corrige.\n\n{ONE}\n\n{TWO}");
    let started = store.update(cx, |s, cx| {
        s.start_task(NewTask {
            repo: Some("C:/Projets/inser".into()), engine: "claude".into(), placement: Some(Placement::Worktree), mode: Some(PermissionMode::Auto),
            consigne: message.clone(), ..Default::default()
        }, cx)
    });
    settle(cx);
    let id = started.await.expect("démarrée");
    settle(cx);
    store.update(cx, |s, cx| s.load_transcript(&id, true, cx)).detach();
    settle(cx);
    store.update(cx, |s, cx| s.open_rewind(&id, 1, cx)).detach();
    settle(cx);
    store.update(cx, |s, cx| s.confirm_rewind(&id, cx)).detach();
    settle(cx);
    let draft = cx.update(|cx| DraftsStore::global(cx).read(cx).draft(&id).text);
    assert_eq!(draft, message);
}
