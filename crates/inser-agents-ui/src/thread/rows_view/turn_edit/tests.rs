//! Tests de l'édition du tour dans le fil. La fixture [`rendered`] est rendable pour les captures
//! du coordinateur : le fil « desk-recette » (trois tours terminés, brouillon « Quatrième texte non
//! envoyé. »), son dernier message et le panneau, sur un harness simulé exclusif ou partagé.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gpui_kit::{AppContext as _, Bounds, Context, Entity, Render, WindowBounds, WindowOptions, size};
use inser_agents::compose::drafts::Draft;
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions, MockTurnEdit};
use inser_agents::harness::{Block, Entry, HarnessClient, PermissionMode, SessionProtocols, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::HarnessLink;
use inser_core::i18n::{Language, with_language};

use super::*;

const DRAFT: &str = "Quatrième texte non envoyé.";
const TURNS: [&str; 3] = ["Tour un.", "Tour deux.", "Tour trois."];

#[test]
fn dev_ins_239_confirmation_locale_distincte_d_une_annulation_dans_les_deux_langues() {
    let text = TextReuse {
        ticket: 1, turn: 8, text: "BOULEAU\n\nTOKEN=***".into(),
        masked: true, attachments: true, review: true,
    };
    for (language, parts) in [
        (Language::French, ["brouillon", "Rien n’est envoyé", "contexte", "fichiers", "masquées", "remarques"]),
        (Language::English, ["draft", "Nothing is sent", "context", "files", "masked", "notes"]),
    ] {
        with_language(language, || {
            let panel = reuse_panel(&text, None);
            assert!(panel.headline.contains("message 8"));
            let detail = panel.detail.unwrap();
            for part in parts { assert!(detail.contains(part), "{detail}"); }
            assert_eq!(panel.text.as_deref(), Some(text.text.as_str()));
            assert_eq!(panel.actions, [(EditAction::AddToDraft, true), (EditAction::Dismiss, true)]);
            let blocked = reuse_panel(&text, Some("Aucun changement"));
            assert_eq!(blocked.actions, [(EditAction::AddToDraft, false), (EditAction::Dismiss, true)]);
            assert!(blocked.detail.unwrap().contains("Aucun changement"));
        });
    }
}

#[gpui_kit::test]
fn dev_ins_239_les_deux_messages_codex_bash_ont_une_commande_locale(cx: &mut gpui_kit::TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        let id = "desk-feuilles";
        let messages = ["HOUX", "BOULEAU"];
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.connected = true;
            s.bash = true;
            s.link = HarnessLink::Ready;
            s.rpc_protocol = Some(4);
            s.tasks.insert(id.into(), serde_json::from_value(serde_json::json!({
                "taskId":id, "repo":"/exemple", "engine":"codex-bash", "state":"idle"
            })).unwrap());
            let log = s.logs.entry(id.into()).or_default();
            log.entries = entries(2);
            log.loaded = true;
            for (i, text) in messages.iter().enumerate() {
                log.entries[2 * i].content = vec![Block::text(text.to_string())];
            }
            s
        });
        AgentsStore::set_global(cx, store.clone());
        let env = RowEnv {
            th: ThreadTheme::get(cx), task_id: id.into(), open: Rc::new(HashSet::new()),
            toggle: Rc::new(|_, _| {}), now: 0, find: None,
        };
        for (i, text) in messages.iter().enumerate() {
            let row = UserRow {
                quoted: None, id: format!("{}:0", i * 2 + 1), ts: i as i64 + 1,
                text: text.to_string(), origin: None,
            };
            assert!(undo_action(&row, &env, cx).is_some(), "commande absente sur {text}");
            assert!(super::super::variant::edit_here_action(&row, &env, cx).is_none());
            assert!(undo_action(&UserRow { text: "Réécrit".into(), ..row }, &env, cx).is_none());
        }
        assert!(store.read(cx).turn_edit(id).is_none());
        assert!(DraftsStore::global(cx).read(cx).draft(id).text.is_empty());
    });
}

fn entries(turns: usize) -> Vec<Entry> {
    (1..=turns)
        .flat_map(|t| {
            let n = t as i64;
            [
                Entry {
                    v: 1,
                    seq: 2 * n - 1,
                    ts_ms: n,
                    turn: Some(n),
                    role: Role::User,
                    message: None,
                    content: vec![Block::text(TURNS[t - 1])],
                    origin: None,
                },
                Entry {
                    v: 1,
                    seq: 2 * n,
                    ts_ms: n,
                    turn: Some(n),
                    role: Role::Assistant,
                    message: None,
                    content: vec![Block::text(format!("Réponse {t}."))],
                    origin: None,
                },
            ]
        })
        .collect()
}

/// Le dernier message de l'utilisateur et le panneau, comme dans le fil.
struct Fixture {
    id: SharedString,
}

impl Render for Fixture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let env = RowEnv {
            th,
            task_id: self.id.clone(),
            open: Rc::new(HashSet::new()),
            toggle: Rc::new(|_, _| {}),
            now: 0,
            find: None,
        };
        let store = AgentsStore::global(cx);
        let row = store.read(cx).logs.get(self.id.as_ref()).and_then(|l| {
            l.entries.iter().rev().find(|e| e.role == Role::User).map(|e| UserRow {
                quoted: None,
                id: format!("{}:0", e.seq),
                ts: e.ts_ms,
                text: e
                    .content
                    .iter()
                    .find_map(|b| b.message_text())
                    .unwrap_or_default()
                    .to_string(),
                    origin: None,
            })
        });
        let message = row.map(|row| super::super::user_message(&row, &env, window, cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .p(px(16.0))
            .children(message)
            .children(turn_edit_panel(&self.id, window, cx))
    }
}

/// Fixture rendable : `exclusive` faux joue l'hôte réel (exclusivité non démontrée). Le harness
/// simulé tient trois tours, en retire le troisième à l'annulation et le remet au rétablissement.
fn rendered(
    cx: &mut gpui_kit::TestAppContext,
    exclusive: bool,
) -> (gpui_kit::AnyWindowHandle, Entity<AgentsStore>, MockHarness) {
    let mock = MockHarness::new(MockOptions::instant());
    mock.set_turn_edit(Some(MockTurnEdit {
        exclusive,
        ..Default::default()
    }));
    let shown = Arc::new(AtomicUsize::new(3));
    mock.set_override(
        "harness_changes",
        Some(Arc::new(|_, _| {
            Box::pin(async { Ok(serde_json::json!({"state":"ready","repo":"/r","base":"b","files":[]})) })
        })),
    );
    let read = shown.clone();
    mock.set_override(
        "harness_transcript",
        Some(Arc::new(move |_, _| {
            let n = read.load(Ordering::SeqCst);
            Box::pin(async move { Ok(serde_json::to_value(entries(n)).unwrap()) })
        })),
    );
    for (method, n) in [("harness_undo_turn", 2), ("harness_redo_turn", 3)] {
        let shown = shown.clone();
        mock.set_override(
            method,
            Some(Arc::new(move |_, _| {
                shown.store(n, Ordering::SeqCst);
                Box::pin(async { Ok(serde_json::json!({"turn":3,"prompt":"Tour trois."})) })
            })),
        );
    }
    let (window, store) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        crate::init(cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            let task = serde_json::from_value(
                serde_json::json!({"taskId": "desk-recette", "repo": "/r", "engine": "codex", "state": "idle"}),
            )
            .expect("session");
            s.tasks.insert("desk-recette".into(), task);
            s.models.insert("codex".into(), vec![]);
            s.meta.entry("desk-recette".into()).or_default().mode = Some(PermissionMode::Auto);
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.rpc_protocol = Some(4);
            s.harness_methods = Some(["harness_undo_turn".to_string(), "harness_redo_turn".to_string()].into());
            s.session_protocols = SessionProtocols {
                turn_edit_protocol: Some(1),
                ..Default::default()
            };
            let log = s.logs.entry("desk-recette".into()).or_default();
            log.loaded = true;
            log.entries = entries(3);
            s
        });
        AgentsStore::set_global(cx, store.clone());
        DraftsStore::global(cx).update(cx, |d, cx| d.set_draft("desk-recette", Draft::text(DRAFT), cx));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: Default::default(),
                size: size(px(720.0), px(480.0)),
            })),
            ..Default::default()
        };
        let observed = store.clone();
        let (window, _) = gpui_kit::open_window(options, cx, move |_, cx| {
            cx.new(|cx| {
                cx.observe(&observed, |_, _, cx| cx.notify()).detach();
                Fixture {
                    id: "desk-recette".into(),
                }
            })
        })
        .unwrap();
        (window, store)
    });
    (window, store, mock)
}

fn draft(cx: &mut gpui_kit::TestAppContext) -> String {
    cx.update(|cx| DraftsStore::global(cx).read(cx).draft("desk-recette").text)
}

// AC-05.1 rendu : le dernier message dit quel tour sera retiré ; après annulation le panneau
// montre le tour retiré, la consigne à côté du brouillon et « Rétablir le tour 3 » ; un clic le
// remet une fois. Le brouillon ne bouge pas.
#[gpui_kit::test]
fn rendu_annuler_puis_retablir_le_tour_3(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let (window, store, mock) = rendered(cx, true);
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("turn-edit-undo").label(), Some("Undo turn 3"));
        assert!(w.try_find("turn-edit-headline").is_none());
        w.click("turn-edit-undo", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        mock.calls_to("harness_undo_turn"),
        [serde_json::json!({"taskId": "desk-recette"})]
    );
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(
            w.find("turn-edit-headline").label(),
            Some("Turn 3 removed from the thread")
        );
        assert!(
            w.find("turn-edit-detail")
                .label()
                .unwrap()
                .contains("Your files and your draft are unchanged.")
        );
        assert_eq!(w.find("turn-edit-text").label(), Some("Recovered message: Tour trois."));
        assert_eq!(w.find("turn-edit-redo").label(), Some("Redo turn 3"));
        assert_eq!(w.find("turn-edit-add").label(), Some("Add to my draft"));
        // Le nouveau sommet : le tour 2.
        assert_eq!(w.find("turn-edit-undo").label(), Some("Undo turn 2"));
        w.click("turn-edit-redo", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        mock.calls_to("harness_redo_turn"),
        [serde_json::json!({"taskId": "desk-recette"})]
    );
    assert_eq!(mock.calls_to("harness_undo_turn").len(), 1);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("turn-edit-headline").is_none());
        assert_eq!(w.find("turn-edit-undo").label(), Some("Undo turn 3"));
    })
    .unwrap();
    assert_eq!(draft(cx), DRAFT);
    let order: Vec<String> = store.read_with(cx, |s, _| {
        s.thread_print("desk-recette")
            .order
            .into_iter()
            .map(|(_, t)| t)
            .collect()
    });
    assert_eq!(order, TURNS);
}

// Hôte sans exclusivité démontrée : « Récupérer mon dernier message » remplace l'annulation ;
// aucun appel ; le texte s'ajoute en tête du brouillon sur demande, sans rien effacer.
#[gpui_kit::test]
fn rendu_sans_exclusivite_recupere_sans_toucher_au_fil(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let (window, _store, mock) = rendered(cx, false);
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("turn-edit-undo").is_none());
        assert_eq!(w.find("turn-edit-recover-row").label(), Some("Recover my last message"));
        w.click("turn-edit-recover-row", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("turn-edit-headline").label(), Some("Message from turn 3"));
        assert!(
            w.find("turn-edit-detail")
                .label()
                .unwrap()
                .contains("The thread wasn’t changed.")
        );
        assert_eq!(draft_in(cx), DRAFT);
        w.click("turn-edit-add", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(draft(cx), format!("Tour trois.\n\n{DRAFT}"));
    assert!(mock.calls_to("harness_undo_turn").is_empty() && mock.calls_to("harness_redo_turn").is_empty());
}

fn draft_in(cx: &mut App) -> String {
    DraftsStore::global(cx).read(cx).draft("desk-recette").text
}

fn view(f: impl FnOnce(&mut TurnEditStateView)) -> PanelInput {
    let mut edit = TurnEditStateView {
        recovered: Some((Some(3), "Tour trois.".into())),
        ..Default::default()
    };
    f(&mut edit);
    PanelInput {
        edit: Some(edit),
        offer: UndoOffer::Ready {
            turn: 2,
            text: "Tour deux.".into(),
        },
    }
}

fn actions(m: &PanelModel) -> Vec<EditAction> {
    m.actions.iter().map(|(a, _)| *a).collect()
}

// FR-005 : quel tour, quelles conséquences, en anglais puis en français ; chaque état garde le
// texte récupéré et n'offre que les commandes sûres.
#[test]
fn panneau_en_anglais_et_en_francais() {
    assert_eq!(
        panel_model(&PanelInput {
            edit: None,
            offer: UndoOffer::Hidden
        }),
        None
    );
    let redo = view(|e| e.redo_turn = Some(3));
    let m = panel_model(&redo).unwrap();
    assert_eq!(m.headline, "Turn 3 removed from the thread");
    assert_eq!(
        actions(&m),
        [EditAction::Redo, EditAction::AddToDraft, EditAction::Dismiss]
    );
    assert_eq!(m.text.as_deref(), Some("Tour trois."));
    with_language(Language::French, || {
        let m = panel_model(&redo).unwrap();
        assert_eq!(m.headline, "Tour 3 retiré du fil");
        assert!(
            m.detail
                .unwrap()
                .starts_with("Tes fichiers et ton brouillon sont inchangés.")
        );
        let labels: Vec<_> = m.actions.iter().map(|(a, _)| a.label()).collect();
        assert_eq!(labels, ["Rétablir le tour", "Ajouter à mon brouillon", "Masquer"]);
        let m = panel_model(&view(|e| e.phase = EditPhase::Pending(EditOp::Undo))).unwrap();
        assert_eq!(m.headline, "Annulation du dernier tour…");
        assert!(m.actions.is_empty());
        assert_eq!(
            panel_model(&view(|e| e.expired = Some("expirée".into())))
                .unwrap()
                .headline,
            "Rétablissement expiré"
        );
        assert_eq!(EditAction::Acknowledge.label(), "J’ai relu le fil");
        assert_eq!(EditAction::RecoverText.label(), "Récupérer mon dernier message");
    });
}

// AC-05.2 : expirée, la suite ne se rétablit plus ; le motif et le texte restent.
#[test]
fn expiration_garde_le_texte_sans_retablir() {
    let m = panel_model(&view(|e| {
        e.expired = Some("A new message was accepted after the undo.".into())
    }))
    .unwrap();
    assert_eq!(m.headline, "Redo expired");
    assert_eq!(m.detail.as_deref(), Some("A new message was accepted after the undo."));
    assert_eq!(m.tone, PanelTone::Warning);
    assert_eq!(actions(&m), [EditAction::AddToDraft, EditAction::Dismiss]);
    assert_eq!(m.text.as_deref(), Some("Tour trois."));
}

// Doute, relecture et reconstruction : aucune commande d'édition ; la confirmation n'est offerte
// qu'au repos ; le refus sur hôte réel propose la récupération indépendante.
#[test]
fn doute_relecture_et_refus() {
    let m = panel_model(&view(|e| e.doubt = Some("No confirmation from the harness.".into()))).unwrap();
    assert_eq!(m.headline, "Edits paused: check the thread");
    assert_eq!(actions(&m), [EditAction::AddToDraft, EditAction::Acknowledge]);
    let m = panel_model(&view(|e| {
        e.rebuilding = true;
        e.doubt = Some("x".into());
    }))
    .unwrap();
    assert_eq!(m.headline, "Rebuilding the thread after the connection closed…");
    assert!(m.actions.is_empty());
    let m = panel_model(&view(|e| {
        e.phase = EditPhase::Replaying(EditOp::Redo);
        e.pending_turn = Some(3);
    }))
    .unwrap();
    assert_eq!(m.headline, "Reading the thread again…");
    let refused = PanelInput {
        edit: Some(TurnEditStateView {
            refusal: Some("Undo is blocked here.".into()),
            ..Default::default()
        }),
        offer: UndoOffer::Blocked {
            reason: "Undo is blocked here.".into(),
            recover: true,
        },
    };
    let m = panel_model(&refused).unwrap();
    assert_eq!(m.headline, "Nothing was changed");
    assert_eq!(actions(&m), [EditAction::RecoverText, EditAction::Dismiss]);
}
