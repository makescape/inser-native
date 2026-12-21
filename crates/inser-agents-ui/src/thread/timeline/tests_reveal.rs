//! US08 : « Ouvrir la source » d'une citation fait défiler le fil cité jusqu'au message et le
//! met en évidence un instant, avec une annonce ; le fil d'une autre session ne bouge pas. Un
//! fil pas encore chargé révèle après chargement, une seule fois ; un message absent (compacté)
//! ou cité sous un autre profil ouvre le fil sans défiler, avec une notice. Sessions de
//! démonstration en mémoire, aucun harness réel.

use super::*;
use crate::thread::composer::Composer;
use crate::thread::references::QuoteDesk;
use gpui_kit::{AnyWindowHandle, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_agents::catalog::set_title;
use inser_agents::compose::drafts::DraftsStore;
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{Block, Entry, PermissionMode, Role};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::TaskLog;
use inser_agents::toasts::ToastsStore;
use inser_core::i18n::{Language, with_language};

macro_rules! el {
    ($($t:tt)*) => {
        &*Box::leak(format!($($t)*).into_boxed_str())
    };
}

const CITED: i64 = 7;
const DECISION: &str = "## Décision\n\nOn **garde le cache** côté serveur.";

fn task(id: &str, repo: &str) -> inser_agents::harness::TaskView {
    serde_json::from_value(serde_json::json!({ "taskId": id, "repo": repo, "engine": "codex", "state": "idle" })).unwrap()
}

/// Un long fil : le message cité est loin du bas.
fn entries(decision_at: Option<i64>) -> Vec<Entry> {
    (1..=60)
        .map(|seq| {
            let role = if seq % 2 == 1 { Role::User } else { Role::Assistant };
            let text = if Some(seq) == decision_at { DECISION.to_string() } else { format!("Message {seq}") };
            Entry { v: 1, seq, ts_ms: seq, turn: Some((seq + 1) / 2), role, message: None, content: vec![Block::text(text)], origin: None }
        })
        .collect()
}

/// Brouillon « a » (alpha) ; fils homonymes « Migration » : `t-alpha` (alpha) et `t-beta` (beta).
fn setup(cx: &mut TestAppContext) -> Entity<AgentsStore> {
    setup_with(cx, entries(Some(CITED)))
}

fn setup_with(cx: &mut TestAppContext, beta: Vec<Entry>) -> Entity<AgentsStore> {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            for (id, repo) in [("a", "/p/alpha"), ("t-alpha", "/p/alpha"), ("t-beta", "/p/beta")] {
                s.tasks.insert(id.into(), task(id, repo));
            }
            s.catalog = set_title(&s.catalog, "t-alpha", Some("Migration"));
            s.catalog = set_title(&s.catalog, "t-beta", Some("Migration"));
            s.logs.insert("t-alpha".into(), TaskLog { entries: entries(None), delta: None, loaded: true });
            s.logs.insert("t-beta".into(), TaskLog { entries: beta, delta: None, loaded: true });
            s.models.insert("codex".into(), vec![]);
            s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
            s.rpc_protocol = Some(3);
            s
        });
        AgentsStore::set_global(cx, store.clone());
        DraftsStore::global(cx).update(cx, |d, _| d.save_delay = std::time::Duration::ZERO);
        // Le message 7 de `t-beta` cité dans le brouillon « a », avec l'accord de transfert.
        QuoteDesk::global(cx).update(cx, |d, cx| {
            d.begin_quote("a", "t-beta", Some(CITED), None, cx);
            d.set_consent("a", true, cx);
            d.confirm("a", cx).unwrap();
        });
        store
    })
}

fn quote_id(cx: &mut TestAppContext) -> String {
    cx.update(|cx| DraftsStore::global(cx).read(cx).excerpt_set("a").and_then(|s| s.references().next().map(|r| r.id.clone())).unwrap())
}

fn small() -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.), px(320.)) })),
        ..Default::default()
    }
}

fn thread(task: &'static str, cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Timeline>) {
    let out = cx.update(|cx| gpui_kit::open_window(small(), cx, |w, cx| cx.new(|cx| Timeline::new(task, w, cx))).unwrap());
    cx.update_window(out.0, |_, w, cx| w.render_frame(cx)).unwrap();
    out
}

fn composer(cx: &mut TestAppContext) -> AnyWindowHandle {
    let (window, _) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| Composer::new("a", w, cx))).unwrap());
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    window
}

/// Clique « Ouvrir la source » sur la carte de la citation.
fn open_source(window: AnyWindowHandle, id: &str, cx: &mut TestAppContext) {
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(el!("reference-open-{id}"), cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn render(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
}

/// `(collé au bas, première ligne visible, ligne mise en évidence)`.
fn state(view: &Entity<Timeline>, cx: &mut TestAppContext) -> (bool, Option<String>, Option<String>) {
    view.read_with(cx, |t, _| {
        let top = t.list.logical_scroll_top();
        let row = match t.items.get(top.item_ix) {
            Some(Item::Row { row, .. }) => Some(row.id().to_owned()),
            _ => None,
        };
        (t.list.is_following_tail(), row, t.revealed.clone())
    })
}

/// Les notices « message cité introuvable » montrées (EN ou FR). Les autres notifications (la
/// lecture du transcript sans harness, par exemple) ne comptent pas.
fn notices(cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| {
        ToastsStore::global(cx)
            .read(cx)
            .items()
            .iter()
            .map(|t| t.text.clone())
            .filter(|t| t.starts_with("Quoted message not found") || t.starts_with("Message cité introuvable"))
            .collect()
    })
}

fn active(store: &Entity<AgentsStore>, cx: &mut TestAppContext) -> Option<String> {
    store.read_with(cx, |s, _| s.shown_panes().get(s.active).cloned())
}

#[gpui_kit::test]
fn ouvrir_la_source_defile_jusqu_au_message_cite(cx: &mut TestAppContext) {
    let store = setup(cx);
    let id = quote_id(cx);
    let (beta_window, beta) = thread("t-beta", cx);
    let (alpha_window, alpha) = thread("t-alpha", cx);
    let start = state(&beta, cx);
    assert!(start.0 && start.2.is_none(), "au départ, collé au bas : {start:?}");
    let alpha_before = state(&alpha, cx);
    let window = composer(cx);
    open_source(window, &id, cx);
    assert_eq!(active(&store, cx).as_deref(), Some("t-beta"));
    render(beta_window, cx);
    let row = format!("{CITED}:0");
    assert_eq!(state(&beta, cx), (false, Some(row.clone()), Some(row.clone())), "défilé jusqu'au message cité, mis en évidence");
    cx.update_window(beta_window, |_, w, _| {
        assert!(w.try_find(el!("thread-revealed-{row}")).is_some(), "la ligne citée est mise en évidence");
        assert_eq!(w.find("thread-reveal-status").label(), Some("Quoted message shown"));
        assert!(w.find("thread-reveal-status").visible(), "l'annonce est exposée à l'accessibilité");
    })
    .unwrap();
    // Aucune autre session ne défile.
    render(alpha_window, cx);
    assert_eq!(state(&alpha, cx), alpha_before);
    cx.update_window(alpha_window, |_, w, _| assert!(w.try_find("thread-reveal-status").is_none())).unwrap();
    assert!(notices(cx).is_empty(), "trouvé : aucune notice");
    // La mise en évidence est brève.
    cx.executor().advance_clock(REVEAL_HIGHLIGHT + Duration::from_millis(100));
    cx.run_until_parked();
    render(beta_window, cx);
    cx.update_window(beta_window, |_, w, _| {
        assert!(w.try_find(el!("thread-revealed-{row}")).is_none());
        assert!(w.try_find("thread-reveal-status").is_none());
    })
    .unwrap();
    // Une seule fois : revenu au bas, le fil y reste aux changements suivants.
    beta.update(cx, |t, cx| {
        t.list.set_follow_mode(FollowMode::Tail);
        t.list.scroll_to_end();
        cx.notify();
    });
    store.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    render(beta_window, cx);
    assert!(state(&beta, cx).0, "la révélation ne se rejoue pas");
}

#[gpui_kit::test]
fn fil_non_charge_revele_apres_chargement_une_seule_fois(cx: &mut TestAppContext) {
    let store = setup(cx);
    let id = quote_id(cx);
    store.update(cx, |s, _| {
        let log = s.logs.get_mut("t-beta").unwrap();
        log.entries.clear();
        log.loaded = false;
    });
    let (beta_window, beta) = thread("t-beta", cx);
    let window = composer(cx);
    open_source(window, &id, cx);
    render(beta_window, cx);
    assert_eq!(state(&beta, cx).2, None, "rien à montrer avant le chargement");
    assert!(notices(cx).is_empty(), "pas encore introuvable");
    // Le transcript arrive.
    store.update(cx, |s, cx| {
        let log = s.logs.get_mut("t-beta").unwrap();
        log.entries = entries(Some(CITED));
        log.loaded = true;
        cx.notify();
    });
    cx.run_until_parked();
    render(beta_window, cx);
    let row = format!("{CITED}:0");
    assert_eq!(state(&beta, cx), (false, Some(row.clone()), Some(row)));
    // Une nouvelle lecture du transcript ne rejoue rien.
    beta.update(cx, |t, cx| {
        t.list.set_follow_mode(FollowMode::Tail);
        t.list.scroll_to_end();
        cx.notify();
    });
    store.update(cx, |s, cx| {
        s.logs.get_mut("t-beta").unwrap().entries.push(Entry { v: 1, seq: 61, ts_ms: 61, turn: Some(31), role: Role::User, message: None, content: vec![Block::text("Suite")], origin: None });
        cx.notify();
    });
    cx.run_until_parked();
    render(beta_window, cx);
    assert!(state(&beta, cx).0);
    assert!(notices(cx).is_empty());
}

// Le message cité est une réponse intermédiaire d'un tour terminé, cachée par son repli : le
// repli s'ouvre, puis le fil défile jusqu'à elle.
#[gpui_kit::test]
fn message_replie_ouvre_son_repli_puis_defile(cx: &mut TestAppContext) {
    let mut beta = entries(Some(CITED));
    // Tour 5 → 8 : trois réponses de l'agent, seule la dernière reste en vue.
    beta.iter_mut().find(|e| e.seq == CITED).unwrap().role = Role::Assistant;
    let store = setup_with(cx, beta);
    let id = quote_id(cx);
    let (beta_window, view) = thread("t-beta", cx);
    let row = format!("{CITED}:0");
    let fold = view.read_with(cx, |t, _| {
        assert!(row_index(&t.items, &row).is_none(), "au départ, caché dans le repli");
        fold_owners(t.rows(), t.turning).remove(&row).expect("un repli le cache")
    });
    let window = composer(cx);
    open_source(window, &id, cx);
    render(beta_window, cx);
    assert_eq!(state(&view, cx), (false, Some(row.clone()), Some(row.clone())));
    view.read_with(cx, |t, _| {
        assert!(t.open.contains(&fold), "le repli est ouvert");
        assert!(t.items.iter().any(|i| matches!(i, Item::Row { row: DisplayRow::Fold(f), .. } if f.id == fold && f.expanded)));
    });
    assert!(notices(cx).is_empty());
    assert_eq!(store.update(cx, |s, _| s.take_reveal("t-beta")), None, "prise une seule fois");
}

#[gpui_kit::test]
fn message_compacte_ou_autre_profil_ouvre_sans_defiler_en_francais(cx: &mut TestAppContext) {
    let store = setup(cx);
    let id = quote_id(cx);
    with_language(Language::French, || {
        // Compacté : le message 7 n'est plus dans le transcript.
        store.update(cx, |s, _| s.logs.get_mut("t-beta").unwrap().entries.retain(|e| e.seq != CITED));
        let (beta_window, beta) = thread("t-beta", cx);
        let window = composer(cx);
        open_source(window, &id, cx);
        render(beta_window, cx);
        assert_eq!(active(&store, cx).as_deref(), Some("t-beta"), "la session s'ouvre quand même");
        assert!(state(&beta, cx).0, "sans défiler");
        assert_eq!(state(&beta, cx).2, None);
        assert_eq!(notices(cx), ["Message cité introuvable : il a peut-être été compacté ou retiré."], "une seule notice");
        cx.update(|cx| ToastsStore::global(cx).update(cx, |t, cx| t.clear(cx)));
        // Sous un autre profil, le même numéro ne désigne rien : aucune demande en attente.
        store.update(cx, |s, cx| {
            s.logs.get_mut("t-beta").unwrap().entries = entries(Some(CITED));
            s.rpc_protocol = Some(1);
            cx.notify();
        });
        open_source(window, &id, cx);
        render(beta_window, cx);
        assert_eq!(active(&store, cx).as_deref(), Some("t-beta"));
        assert_eq!(state(&beta, cx).2, None, "rien n'est mis en évidence");
        assert!(state(&beta, cx).0, "sans défiler");
        assert_eq!(store.update(cx, |s, _| s.take_reveal("t-beta")), None, "aucune révélation en attente");
        assert_eq!(notices(cx), ["Message cité introuvable : il a été cité avec un autre profil."]);
    });
}

#[gpui_kit::test]
fn gtr_deux_fenetres_relecture_et_prise_de_main(cx: &mut TestAppContext) {
    use inser_agents::store::HarnessLink;
    for (language, notice, retry, take) in [
        (Language::English, "Service restarted. Review required.", "Retry", "Take control"),
        (Language::French, "Service relancé. À relire.", "Réessayer", "Prendre la main"),
    ] {
        with_language(language, || {
            let store = setup(cx);
            let draft = quote_id(cx);
            store.update(cx, |s, cx| {
                s.service_link = Some(inser_core::harness::service::Connection {
                    writer: false, generation: 2, cursor: 0, interrupted: false, uncertain: 0,
                });
                for (id, kind) in [("autorisation", "tool"), ("confiance", "trust")] {
                    s.cards.insert(id.into(), serde_json::from_value(serde_json::json!({
                        "id": id, "taskId": "t-alpha", "turn": 1, "kind": kind,
                        "name": "fs.write", "summary": "test", "groupable": true
                    })).unwrap());
                }
                s.questions.insert("q".into(), QuestionRequest {
                    id: "q".into(), task_id: "t-beta".into(), turn: 1, questions: vec![],
                });
                s.service_restarted = true;
                s.link = HarnessLink::Lost { reason: "transcription".into(), attempts: None };
                cx.notify();
            });
            for task in ["t-alpha", "t-beta"] {
                let (window, view) = thread(task, cx);
                view.read_with(cx, |t, _| {
                    assert!(!t.has_requests);
                    assert!(t.items.iter().any(|i| matches!(i, Item::Row { .. })));
                    assert!(!t.items.iter().any(|i| matches!(i, Item::Approval { .. } | Item::Question { .. } | Item::Plan(_))));
                });
                cx.update_window(window, |_, w, _| {
                    let label = w.try_find("service-review").expect("avis de relecture");
                    assert_eq!(label.label(), Some(format!("{notice} transcription").as_str()));
                    assert_eq!(w.try_find("service-review-retry").unwrap().label(), Some(retry));
                }).unwrap();
            }
            store.update(cx, |s, cx| {
                s.cards.clear();
                s.questions.clear();
                s.link = HarnessLink::Ready;
                s.connected = true;
                cx.notify();
            });
            let readonly = if language == Language::French { "Consultation seule" } else { "Read only" };
            assert!(store.read_with(cx, |s, _| s.read_only_service().unwrap().starts_with(readonly)));
            let window = composer(cx);
            cx.update_window(window, |_, w, _| {
                assert_eq!(w.try_find("service-take-control").unwrap().label(), Some(take));
            }).unwrap();
            assert_eq!(quote_id(cx), draft);
        });
    }
}
