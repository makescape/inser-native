//! Tests de « Modifier depuis ici » (US06, T029). La fixture [`rendered`] est rendable pour les
//! captures du coordinateur : le fil « desk-recette-us06 » (quatre tours terminés, brouillon
//! « Brouillon existant de la source. »), ses quatre messages, le panneau de la variante et celui
//! de l'édition du tour, sur le harness simulé avec ou sans le double strict de qualification
//! (deux états de `src/filtre.rs`, un fichier non suivi `notes-locales.txt`).

use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::{AppContext as _, Bounds, Context, Entity, Render, WindowBounds, WindowOptions, size};
use inser_agents::compose::drafts::Draft;
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{Block, Entry, HarnessClient, PermissionMode, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::review::variant::double::{Fault, VariantDouble, install_for_tests, us06_point};
use inser_agents::store::HarnessLink;
use inser_core::i18n::{Language, with_language};

use super::*;
use crate::thread::rows_view::turn_edit::turn_edit_panel;

const ID: &str = "desk-recette-us06";
const DRAFT: &str = "Brouillon existant de la source.";
const TURNS: [&str; 4] = ["Tour un.", "Tour deux.", "Tour trois.", "Tour quatre."];

fn entries() -> Vec<Entry> {
    (1..=4)
        .flat_map(|t: i64| {
            [
                Entry { v: 1, seq: 2 * t - 1, ts_ms: t, turn: Some(t), role: Role::User, message: None, content: vec![Block::text(TURNS[t as usize - 1])], origin: None },
                Entry { v: 1, seq: 2 * t, ts_ms: t, turn: Some(t), role: Role::Assistant, message: None, content: vec![Block::text(format!("Réponse {t}."))], origin: None },
            ]
        })
        .collect()
}

/// Les messages du fil et les deux panneaux, comme dans le fil et au-dessus de la file.
struct Fixture;

impl Render for Fixture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let env = RowEnv {
            th,
            task_id: ID.into(),
            open: Rc::new(HashSet::new()),
            toggle: Rc::new(|_, _| {}),
            now: 0,
            find: None,
        };
        let store = AgentsStore::global(cx);
        let rows: Vec<UserRow> = store.read(cx).logs.get(ID).map(|l| {
            l.entries.iter().filter(|e| e.role == Role::User).map(|e| UserRow {
                quoted: None,
                id: format!("{}:0", e.seq),
                ts: e.ts_ms,
                text: e.content.iter().find_map(|b| b.message_text()).unwrap_or_default().to_string(),
                origin: None,
            }).collect()
        }).unwrap_or_default();
        let messages: Vec<AnyElement> = rows.iter().map(|row| super::super::user_message(row, &env, window, cx)).collect();
        div()
            .size_full()
            .flex()
            .flex_col()
            .p(px(16.0))
            .children(messages)
            .children(variant_panel(ID, window, cx))
            .children(turn_edit_panel(ID, window, cx))
    }
}

/// Fixture rendable : `qualified` faux joue un hôte sans garantie (aucun double).
fn rendered(cx: &mut gpui_kit::TestAppContext, qualified: bool) -> (gpui_kit::AnyWindowHandle, Entity<AgentsStore>, MockHarness, VariantDouble) {
    let mock = MockHarness::new(MockOptions::instant());
    mock.set_override("harness_transcript", Some(std::sync::Arc::new(|_, _| {
        Box::pin(async { Ok(serde_json::to_value(entries()).unwrap()) })
    })));
    let double = VariantDouble::new();
    let (window, store) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        if qualified {
            assert!(install_for_tests(cx, double.clone()));
        }
        crate::init(cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            let task = serde_json::from_value(serde_json::json!({"taskId": ID, "repo": "/r", "engine": "codex", "state": "idle"})).expect("session");
            s.tasks.insert(ID.into(), task);
            s.models.insert("codex".into(), vec![]);
            s.meta.entry(ID.into()).or_default().mode = Some(PermissionMode::Auto);
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.rpc_protocol = Some(4);
            let log = s.logs.entry(ID.into()).or_default();
            log.loaded = true;
            log.entries = entries();
            s
        });
        AgentsStore::set_global(cx, store.clone());
        DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(ID, Draft::text(DRAFT), cx));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(760.0), px(900.0)) })),
            ..Default::default()
        };
        let observed = store.clone();
        let (window, _) = gpui_kit::open_window(options, cx, move |_, cx| {
            cx.new(|cx| {
                cx.observe(&observed, |_, _, cx| cx.notify()).detach();
                Fixture
            })
        })
        .unwrap();
        (window, store)
    });
    (window, store, mock, double)
}

fn draft(cx: &mut gpui_kit::TestAppContext, key: &str) -> String {
    cx.update(|cx| DraftsStore::global(cx).read(cx).draft(key).text)
}

fn no_host_effect(mock: &MockHarness) {
    for method in ["harness_fork_task", "harness_send", "harness_undo_turn", "harness_redo_turn", "harness_restore_checkpoint"] {
        assert!(mock.calls_to(method).is_empty(), "{method}");
    }
}

// AC-06.2 rendu (anglais) : chaque message offre « Modifier depuis ici » ; la comparaison montre la
// frontière, les messages laissés, les effets non annulés, les choix et les écarts ; « Repartir des
// fichiers de ce point » change les écarts ; la confirmation crée la variante et son seul brouillon.
#[gpui_kit::test]
fn rendu_modifier_depuis_ici_repartir_du_point_puis_brouillon(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let (window, store, mock, double) = rendered(cx, true);
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        for turn in 1..=4 {
            let label = format!("Edit from message {turn}");
            let element = gpui_kit::ElementId::Name(format!("variant-edit-{turn}").into());
            assert_eq!(w.find(element).label(), Some(label.as_str()));
        }
        assert!(w.try_find("variant-headline").is_none());
        w.click("variant-edit-2", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("variant-headline").label(), Some("Edit from message 2"));
        assert_eq!(
            w.find("variant-boundary").label(),
            Some("Starts just before message 2: keeps 1 earlier message(s), up to the end of turn 1.")
        );
        assert_eq!(w.find("variant-affected-0").label(), Some("Message 2: Tour deux."));
        assert_eq!(w.find("variant-affected-2").label(), Some("Message 4: Tour quatre."));
        assert!(w.find("variant-external-0").label().unwrap().contains("never undone"));
        assert_eq!(w.find("variant-choice-keep").role(), Some(gpui_kit::Role::RadioButton));
        assert_eq!(w.find("variant-choice-keep").label(), Some("Keep my files"));
        assert_eq!(w.find("variant-untracked-0").role(), Some(gpui_kit::Role::CheckBox));
        assert_eq!(w.find("variant-untracked-0").label(), Some("notes-locales.txt"));
        assert_eq!(w.find("variant-diffs-0").label(), Some("notes-locales.txt: untracked, copied"));
        assert_eq!(w.find("variant-text").label(), Some("Draft of the variant: Tour deux."));
        assert_eq!(w.find("variant-confirm").label(), Some("Create the variant"));
        w.click("variant-choice-point", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("variant-choice-point").label(), Some("Start from this point’s files"));
        assert!(w.try_find("variant-untracked-0").is_none());
        let diffs: Vec<String> = (0..2)
            .map(|i| {
                let element = gpui_kit::ElementId::Name(format!("variant-diffs-{i}").into());
                w.find(element).label().unwrap().to_string()
            })
            .collect();
        assert!(diffs.iter().any(|d| d == "src/filtre.rs: earlier version in the variant"), "{diffs:?}");
        assert!(diffs.iter().any(|d| d == "notes-locales.txt: untracked, stays in the source only"), "{diffs:?}");
        w.click("variant-confirm", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let (variant_id, text) = store.read_with(cx, |s, _| s.variant_draft(ID)).expect("brouillon de la variante");
    assert_eq!(text, TURNS[1]);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("variant-headline").label(), Some("Variant ready: draft from message 2"));
        let detail = w.find("variant-detail").label().unwrap().to_string();
        assert!(detail.contains("Start from this point’s files") && detail.contains("Nothing was sent"), "{detail}");
        assert_eq!(w.find("variant-text").label(), Some("Draft of the variant: Tour deux."));
        assert_eq!(w.find("variant-dismiss").label(), Some("Dismiss"));
    })
    .unwrap();
    assert_eq!(draft(cx, &variant_id), TURNS[1]);
    assert_eq!(draft(cx, ID), DRAFT);
    assert_eq!(double.copy_of(&variant_id).unwrap().tree, us06_point(1));
    assert_eq!(store.read_with(cx, |s, _| s.thread_print(ID).order.len()), 4);
    no_host_effect(&mock);
}

// AC-06.1 et AC-06.3 rendus en français : « Conserver mes fichiers », copie incomplète affichée non
// démarrée avec ses deux issues, puis « Reprendre la copie » termine la même variante.
#[gpui_kit::test]
fn rendu_en_francais_copie_incomplete_puis_reprise(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let (window, store, mock, double) = rendered(cx, true);
    cx.run_until_parked();
    with_language(Language::French, || {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("variant-edit-2").label(), Some("Modifier depuis le message 2"));
            w.click("variant-edit-2", cx);
        })
        .unwrap();
        cx.run_until_parked();
        double.push_fault(Fault::Partial);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("variant-headline").label(), Some("Modifier depuis le message 2"));
            assert_eq!(w.find("variant-choice-keep").label(), Some("Conserver mes fichiers"));
            assert_eq!(w.find("variant-choice-point").label(), Some("Repartir des fichiers de ce point"));
            assert_eq!(w.find("variant-confirm").label(), Some("Créer la variante"));
            assert_eq!(w.find("variant-draft-only").label(), Some("Garder le brouillon seul"));
            assert!(w.find("variant-detail").label().unwrap().contains("rien n’est envoyé"));
            w.click("variant-confirm", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("variant-headline").label(), Some("Variante depuis le message 2 non démarrée"));
            let detail = w.find("variant-detail").label().unwrap().to_string();
            assert!(detail.contains("notes-locales.txt manque") && detail.contains("source est inchangée"), "{detail}");
            assert_eq!(w.find("variant-resume").label(), Some("Reprendre la copie"));
            assert_eq!(w.find("variant-draft-only").label(), Some("Garder le brouillon seul"));
            w.click("variant-resume", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("variant-headline").label(), Some("Variante prête : brouillon depuis le message 2"));
        })
        .unwrap();
    });
    let (variant_id, _) = store.read_with(cx, |s, _| s.variant_draft(ID)).expect("brouillon");
    assert_eq!(double.copies(), std::slice::from_ref(&variant_id));
    assert_eq!(draft(cx, &variant_id), TURNS[1]);
    assert_eq!(draft(cx, ID), DRAFT);
    no_host_effect(&mock);
}

// Hôte sans garantie : le geste ne crée rien, le texte du message est récupéré à côté du brouillon
// avec le motif (panneau US05) ; aucun appel au harness.
#[gpui_kit::test]
fn rendu_hote_sans_garantie_recupere_le_texte(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let (window, _store, mock, double) = rendered(cx, false);
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("variant-edit-2", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("variant-headline").is_none());
        assert_eq!(w.find("turn-edit-headline").label(), Some("Message from turn 2"));
        assert!(w.find("turn-edit-detail").label().unwrap().contains("doesn’t guarantee"));
        assert_eq!(w.find("turn-edit-text").label(), Some("Recovered message: Tour deux."));
    })
    .unwrap();
    assert_eq!(draft(cx, ID), DRAFT);
    assert!(double.calls().is_empty());
    no_host_effect(&mock);
}

// États du panneau : rien sans variante, copie en cours sans commande, refus seul avec « Masquer ».
#[test]
fn etats_du_panneau_en_anglais_et_en_francais() {
    assert_eq!(variant_model(&VariantView::default()), None);
    let busy = VariantView { busy: true, ..Default::default() };
    let m = variant_model(&busy).unwrap();
    assert!(m.actions.is_empty() && m.headline.starts_with("Creating the variant"));
    let refused = VariantView { refusal: Some("Nothing was copied: the thread changed.".into()), ..Default::default() };
    let m = variant_model(&refused).unwrap();
    assert_eq!((m.headline.as_str(), m.tone, m.actions.clone()), ("Nothing was copied", VariantTone::Warning, vec![VariantAction::Dismiss]));
    with_language(Language::French, || {
        assert_eq!(variant_model(&refused).unwrap().headline, "Rien n’a été copié");
        assert_eq!(VariantAction::Resume.label(), "Reprendre la copie");
        assert_eq!(VariantAction::Cancel.label(), "Annuler");
    });
}
