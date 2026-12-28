//! Revenir à un message, du bouton au résultat, sur le double qui annonce
//! `turnHistoryProtocol: 1` et `variantForkProtocol: 1`. La fixture rend chaque message du fil et le
//! panneau, comme la vraie vue.

use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, Context, Entity, Render, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::compose::drafts::{Draft, DraftsStore};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::named::{NamedReply, NamedTurns};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::*;
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::NewTask;
use inser_agents::store::history::RewindStop;
use inser_agents::thread::rows::{DisplayRow, Row, build_rows, plan_timeline};
use inser_core::i18n::{Language, with_language};
use serde_json::json;

use super::super::turn_edit::turn_edit_panel;
use super::super::variant::variant_panel;
use super::*;

#[test]
fn dev_ins_189_bash_ne_promet_ni_copie_ni_retour_des_fichiers() {
    let mut store = AgentsStore::empty();
    store.bash = true;
    for last in [true, false] {
        let fr = with_language(Language::French, || rewind_hint(&store, last));
        let en = with_language(Language::English, || rewind_hint(&store, last));
        assert!(fr.contains("Tes fichiers restent tels quels.") && !fr.contains("nouvelle session"));
        assert!(en.contains("Your files stay as they are.") && !en.contains("new session"));
    }
}

#[test]
fn bash_explique_la_conservation_des_fichiers_sans_promettre_de_copie() {
    let mut state = RewindState::default();
    state.phase = RewindPhase::Choosing;
    state.target = Some(inser_agents::store::history::RewindTarget {
        turn: 3, text: "Trois.".into(), guides: vec![], later_guides: 0,
    });
    state.view = Some(TurnHistoryView {
        revision: Some(2), busy: false, turns: vec![1, 3],
        undo: Some(TurnRef { turn: 3, prompt: "Trois.".into() }),
        redo: None, files: vec![TurnFiles::Keep], receipt: None, preview: None,
    });
    assert!(!state.can_restore());
    let model = with_language(Language::French, || rewind_model(&state, false, &[], str::to_owned).unwrap());
    assert!(model.routes.is_empty() && model.files.is_empty() && model.untracked.is_none());
    assert!(model.lines.iter().any(|line| line.contains("Tes fichiers restent tels quels.")));
    assert_eq!(model.actions[0].1, "Annuler et garder mes fichiers");
}

#[test]
fn dev_ins_236_le_message_est_a_modifier_et_le_dossier_est_partage() {
    let mut state = RewindState::default();
    state.phase = RewindPhase::Choosing;
    state.target = Some(inser_agents::store::history::RewindTarget {
        turn: 10, text: "MANGUE".into(), guides: vec![], later_guides: 0,
    });
    state.view = Some(TurnHistoryView {
        revision: Some(2), busy: false, turns: vec![1, 8, 10, 11],
        undo: Some(TurnRef { turn: 11, prompt: "Onze.".into() }),
        redo: None, files: vec![TurnFiles::Keep], receipt: None, preview: None,
    });
    state.route = RewindRoute::Apart;
    for (language, summary, folder, draft, button) in [
        (Language::French, "résumé jusqu’à la réponse 8", "même dossier", "message 10", "Créer la conversation dans ce dossier"),
        (Language::English, "summary through response 8", "same folder", "message 10", "Create the conversation in this folder"),
    ] {
        let model = with_language(language, || rewind_model(&state, true, &[], str::to_owned).unwrap());
        assert_eq!(model.routes.len(), 2);
        assert_eq!(model.quote.as_deref(), Some("MANGUE"));
        assert!(model.files.is_empty() && model.untracked.is_none());
        let lines = model.lines.join(" ");
        assert!(lines.contains(summary) && lines.contains(folder) && lines.contains(draft), "{lines}");
        assert_eq!(model.actions[0].1, button);
    }
}

const DRAFT: &str = "Suite déjà écrite.";

/// Le panneau réel et le défilement de son volet, sans client ni appel d'hôte.
struct CompactPanel {
    width: f32,
    language: Language,
}

impl Render for CompactPanel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut state = RewindState::default();
        state.phase = RewindPhase::Choosing;
        state.target = Some(inser_agents::store::history::RewindTarget {
            turn: 10, text: "F".repeat(386), guides: vec![], later_guides: 0,
        });
        state.view = Some(TurnHistoryView {
            revision: Some(0), busy: false, turns: (1..=10).collect(),
            undo: Some(TurnRef { turn: 10, prompt: "F".repeat(386) }),
            redo: None, files: vec![TurnFiles::Keep], receipt: None, preview: None,
        });
        state.route = RewindRoute::Apart;
        let panel = with_language(self.language, || {
            let model = rewind_model(&state, true, &[], str::to_owned).unwrap();
            render_rewind_panel("compact", state, model, w, cx)
        });
        div().flex().size_full()
            .child(div().id("test-dock").test_support().flex_none().w(px(self.width)).h(px(156.))
                .flex().flex_col().overflow_y_scroll().child(panel).child(div().flex_none().h(px(34.))))
            .child(div().flex_1().h_full().bg(gpui_kit::white()))
    }
}

#[gpui_kit::test]
fn dev_ins_238_panneau_dans_le_volet_et_details_cliquables(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        let s = cx.new(|_| AgentsStore::empty());
        AgentsStore::set_global(cx, s);
    });
    for (width, language) in [(320., Language::French), (216., Language::French), (240., Language::English), (580., Language::English)] {
        let window = cx.update(|cx| {
            let bounds = WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(720.), px(480.)) });
            let options = WindowOptions { window_bounds: Some(bounds), ..Default::default() };
            gpui_kit::open_window(options, cx, move |_, cx| cx.new(|_| CompactPanel { width, language })).unwrap().0
        });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            for _ in 0..3 { w.render_frame(cx); }
            let dock = w.find("test-dock").bounds();
            let inside = |w: &mut Window, name: &'static str| {
                let area = w.find(name).bounds();
                assert!(area.left() >= dock.left() && area.right() <= dock.right() && area.size.width > px(0.),
                    "{name} {area:?} hors volet {dock:?}");
            };
            for name in ["rewind-details", "rewind-headline", "rewind-quote", "rewind-detail", "rewind-here", "rewind-apart", "rewind-confirm", "rewind-close"] {
                inside(w, name);
            }
            let before = w.find("rewind-detail").label().unwrap().to_owned();
            assert!(w.find("rewind-details").visible());
            assert_eq!(w.find("rewind-details").expanded(), Some(false));
            w.click("rewind-details", cx);
            w.render_frame(cx);
            assert_eq!(w.find("rewind-details").expanded(), Some(true));
            let after = w.find("rewind-detail").label().unwrap().to_owned();
            assert_ne!(before, after);
            let parts = match language {
                Language::French => ["brouillon", "message 10", "réponse 9", "dossier", "envoyé"],
                _ => ["draft", "message 10", "response 9", "folder", "sent"],
            };
            for part in parts { assert!(before.to_lowercase().contains(part), "{before}"); }
            w.scroll("rewind-headline", gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-900.))), cx);
            w.render_frame(cx);
            for action in ["rewind-confirm", "rewind-close"] {
                inside(w, action);
                let b = w.find(action).bounds();
                assert!(b.top() >= dock.top() && b.bottom() <= dock.bottom(), "{action} {b:?} hors volet {dock:?}");
            }
        }).unwrap();
    }
}

struct Fixture {
    id: SharedString,
}

impl Render for Fixture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let env = RowEnv {
            th: ThreadTheme::get(cx),
            task_id: self.id.clone(),
            open: Rc::new(HashSet::new()),
            toggle: Rc::new(|_, _| {}),
            now: 0,
            find: None,
        };
        let store = AgentsStore::global(cx);
        let rows = build_rows(store.read(cx).entries_of(&self.id), false);
        let messages: Vec<_> = plan_timeline(&rows, &Default::default()).into_iter().filter_map(|row| match row {
            DisplayRow::User { row, .. } => Some(super::super::user_message(&row, &env, window, cx)),
            DisplayRow::Assistant { row, meta } => Some(super::super::assistant_message(&row, meta, false, &env, window, cx)),
            _ => None,
        }).collect();
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(messages)
            // Dans l'ordre de `queue_tray` : la variante, puis l'édition.
            .children(variant_panel(&self.id, window, cx))
            .children(turn_edit_panel(&self.id, window, cx))
    }
}

struct Bench {
    window: AnyWindowHandle,
    store: Entity<AgentsStore>,
    mock: MockHarness,
    named: NamedTurns,
    id: String,
}

fn settle(mock: &MockHarness, cx: &mut TestAppContext) {
    for _ in 0..20 {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(5));
        cx.run_until_parked();
        mock.settle();
        cx.run_until_parked();
    }
}

impl Bench {
    /// Trois messages et un brouillon commencé.
    async fn new(cx: &mut TestAppContext) -> Self {
        let mock = MockHarness::new(MockOptions::instant());
        let named = NamedTurns::install(&mock);
        let store = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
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
        let connect = store.update(cx, |s, cx| s.connect(cx));
        settle(&mock, cx);
        connect.await;
        settle(&mock, cx);
        let started = store.update(cx, |s, cx| {
            s.start_task(NewTask {
                repo: Some("C:/Projets/inser".into()),
                engine: "claude".into(),
                placement: Some(Placement::Worktree),
                mode: Some(PermissionMode::Auto),
                consigne: "Un.".into(),
                ..Default::default()
            }, cx)
        });
        settle(&mock, cx);
        let id = started.await.expect("démarrée");
        settle(&mock, cx);
        for text in ["Deux.", "Trois."] {
            let sent = store.update(cx, |s, cx| s.send(&id, text.into(), None, None, cx));
            settle(&mock, cx);
            assert!(sent.await);
            settle(&mock, cx);
        }
        store.update(cx, |s, cx| s.load_transcript(&id, true, cx)).detach();
        settle(&mock, cx);
        let window = cx.update(|cx| {
            DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(&id, Draft::text(DRAFT), cx));
            let bounds = WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(760.0), px(1100.0)) });
            let (observed, id) = (store.clone(), SharedString::from(id.clone()));
            let options = WindowOptions { window_bounds: Some(bounds), ..Default::default() };
            gpui_kit::open_window(options, cx, move |_, cx| {
                cx.new(|cx| {
                    cx.observe(&observed, |_, _, cx| cx.notify()).detach();
                    Fixture { id }
                })
            })
            .unwrap()
            .0
        });
        mock.clear_calls();
        let bench = Self { window, store, mock, named, id };
        bench.settle(cx);
        bench
    }

    fn settle(&self, cx: &mut TestAppContext) {
        settle(&self.mock, cx);
    }

    fn click(&self, id: &'static str, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, w, cx| {
            w.render_frame(cx);
            w.click(id, cx);
        })
        .unwrap();
        self.settle(cx);
    }

    fn hover_response(&self, turn: i64, cx: &mut TestAppContext) {
        let id = self.store.read_with(cx, |s, _| {
            let rows = build_rows(s.entries_of(&self.id), false);
            rows.into_iter().rev().find_map(|row| match row {
                Row::Assistant(row) if s.response_turn(&self.id, &row) == Some(turn) => Some(row.id),
                _ => None,
            }).unwrap()
        });
        cx.update_window(self.window, |_, w, cx| {
            w.render_frame(cx);
            w.hover(SharedString::from(format!("assistant-msg-{id}")), cx);
        }).unwrap();
        self.settle(cx);
    }

    /// Le nom accessible d'un élément, s'il est rendu.
    fn label(&self, id: &'static str, cx: &mut TestAppContext) -> Option<String> {
        cx.update_window(self.window, |_, w, cx| {
            w.render_frame(cx);
            w.try_find(id).and_then(|found| found.label().map(str::to_owned))
        })
        .unwrap()
    }

    /// Le texte sous le titre, ligne par ligne.
    fn lines(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.label("rewind-detail", cx).map(|text| text.lines().map(str::to_owned).collect()).unwrap_or_default()
    }

    fn draft(&self, cx: &mut TestAppContext) -> String {
        cx.update(|cx| DraftsStore::global(cx).read(cx).draft(&self.id).text)
    }
}

#[gpui_kit::test]
async fn dev_ins_189_partir_de_la_derniere_reponse_apres_confirmation(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    assert_eq!(b.label("rewind-response-3", cx).as_deref(), Some("Fork from this response"));
    b.hover_response(3, cx);
    b.click("rewind-response-3", cx);
    assert_eq!(b.label("rewind-headline", cx).as_deref(), Some("Fork from response 3?"));
    assert_eq!(b.label("rewind-here", cx), None);
    assert_eq!(b.label("rewind-apart", cx), None);
    assert_eq!(b.label("rewind-confirm", cx).as_deref(), Some("Open the new session"));
    assert!(b.lines(cx).join(" ").contains("through response 3"));
    assert_eq!(both(&b.store.read_with(cx, |s, _| s.rewind(&b.id).unwrap().clone()))[1].headline, "Partir de la réponse 3 ?");
    b.click("rewind-close", cx);
    assert_eq!(b.label("rewind-headline", cx), None);
    assert!(b.mock.calls_to(FORK_METHOD).is_empty());
    b.hover_response(3, cx);
    b.click("rewind-response-3", cx);
    b.click("rewind-restore", cx);
    b.click("rewind-confirm", cx);
    let calls = b.mock.calls_to(FORK_METHOD);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["anchorTurn"], 3);
    assert_eq!(calls[0]["files"], "fromPoint");
    assert!(b.mock.calls_to(UNDO_METHOD).is_empty());
    assert_eq!(b.draft(cx), DRAFT);
    let fork = calls[0]["forkId"].as_str().unwrap();
    cx.update(|cx| {
        let drafts = DraftsStore::global(cx);
        assert!(drafts.read(cx).draft(fork).text.is_empty());
        assert!(drafts.read(cx).draft(fork).files.is_empty());
    });
}

#[gpui_kit::test]
async fn dev_ins_189_la_confirmation_bash_nommee_ne_propose_ni_copie_ni_restauration(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.hover_response(3, cx);
    b.click("rewind-response-3", cx);
    let mut state = b.store.read_with(cx, |s, _| s.rewind(&b.id).unwrap().clone());
    let view = state.view.as_mut().unwrap();
    view.revision = Some(0);
    view.files = vec![TurnFiles::Keep];
    view.preview = None;
    let [en, fr] = both(&state);
    for model in [&en, &fr] {
        assert!(model.files.is_empty() && model.routes.is_empty() && model.untracked.is_none());
        assert_eq!(model.actions[0].0, RewindCommand::Confirm);
        assert_eq!(model.actions[1].0, RewindCommand::Close);
    }
    assert!(en.lines.join(" ").contains("same folder"));
    assert!(fr.lines.join(" ").contains("même dossier"));
    assert_eq!(fr.actions[0].1, "Créer la conversation dans ce dossier");
    assert!(b.mock.calls_to(FORK_METHOD).is_empty());
}

#[gpui_kit::test]
async fn dev_ins_189_sans_variante_ne_pas_promettre_de_nouvelle_session(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.store.update(cx, |s, cx| {
        s.session_protocols.variant_fork_protocol = None;
        cx.notify();
    });
    assert_eq!(b.label("rewind-response-3", cx), None);
    let detail = cx.update_window(b.window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find("rewind-to-2").unwrap().description().unwrap().to_string()
    }).unwrap();
    assert!(!detail.contains("new session"), "{detail}");
}

#[gpui_kit::test]
async fn la_confirmation_sans_fichier_modifie_nomme_le_message(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.named.set_files(3, &[]);
    b.click("rewind-undo", cx);
    assert_eq!(b.label("rewind-confirm", cx).as_deref(), Some("Undo message 3"));
    assert_ne!(b.label("rewind-undo", cx), b.label("rewind-confirm", cx));
    assert!(b.mock.calls_to(UNDO_METHOD).is_empty());
}

/// Du bouton au résultat : le panneau dit ce que deviendront les fichiers avant tout appel, le
/// bouton dit ce qu'il fait, et le message se remet avec ses fichiers.
#[gpui_kit::test]
async fn annuler_le_dernier_message_montre_ses_fichiers_puis_le_remet(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.named.set_files(3, &["src/a.rs"]);
    assert_eq!(b.label("rewind-undo", cx).as_deref(), Some("Undo this message"));
    assert_eq!(b.label("turn-edit-recover-row", cx), None, "l'ancien geste disparaît");
    assert_eq!(b.label("rewind-headline", cx), None);

    b.click("rewind-undo", cx);
    assert_eq!(b.label("rewind-headline", cx).as_deref(), Some("Undo message 3?"));
    assert_eq!(b.label("rewind-quote", cx).as_deref(), Some("Message: Trois."));
    assert_eq!(b.label("rewind-confirm", cx).as_deref(), Some("Undo and keep my files"));
    // « Garder » est choisi : nommer des fichiers ferait croire qu'ils vont changer.
    assert_eq!(b.lines(cx), [
        "The agent resumes from a summary without message 3 or its reply.",
        "You can restore message 3 until you send a new message.",
    ]);
    assert!(b.mock.calls_to(UNDO_METHOD).is_empty(), "rien avant le choix");

    b.click("rewind-restore", cx);
    assert_eq!(b.label("rewind-confirm", cx).as_deref(), Some("Undo and revert my files"));
    assert_eq!(b.lines(cx)[1], "Undoing message 3 reverts src/a.rs.");
    b.click("rewind-confirm", cx);
    assert_eq!(b.mock.calls_to(UNDO_METHOD)[0]["files"], "restore");
    assert_eq!(b.label("rewind-headline", cx).as_deref(), Some("Message 3 undone"));
    assert_eq!(b.lines(cx), [
        "Files reverted to before message 3: src/a.rs.",
        "Message 3 is in the draft. The agent resumes from a summary of the rest.",
        "With its files, message 3 restores src/a.rs.",
    ]);
    assert_eq!(b.draft(cx), format!("Trois.\n\n{DRAFT}"));

    assert_eq!(b.label("rewind-redo-files", cx).as_deref(), Some("Restore message 3 and its files"));
    b.click("rewind-redo-files", cx);
    assert_eq!(b.mock.calls_to(REDO_METHOD)[0]["files"], "restore");
    assert_eq!(b.label("rewind-headline", cx).as_deref(), Some("Message 3 restored"));
    assert_eq!(b.draft(cx), DRAFT);
    b.click("rewind-close", cx);
    assert_eq!(b.label("rewind-headline", cx), None);
}

/// Un message plus ancien : deux voies nommées, et le bouton de chaque message.
#[gpui_kit::test]
async fn revenir_plus_loin_offre_deux_voies(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    assert_eq!(b.label("rewind-to-3", cx), None, "le dernier message n'a qu'un bouton");
    assert_eq!(b.label("rewind-to-1", cx).as_deref(), Some("Go back to message 1"));
    b.click("rewind-to-2", cx);
    assert_eq!(b.label("rewind-headline", cx).as_deref(), Some("Go back to message 2?"));
    assert_eq!(b.label("rewind-here", cx).as_deref(), Some("In this session"));
    assert_eq!(b.label("rewind-apart", cx).as_deref(), Some("In a new session"));
    assert!(b.lines(cx)[0].starts_with("The agent resumes from a summary without messages 2 and 3 or their replies."));
    b.click("rewind-restore", cx);
    assert_eq!(b.lines(cx)[1], "Files changed by messages 2 and 3 are reverted to before message 2. It stops at a message that can’t be undone.");
    b.click("rewind-keep", cx);

    b.click("rewind-apart", cx);
    assert!(b.lines(cx)[0].starts_with("The new session keeps the earlier messages and opens message 2 for editing."));
    assert_eq!(b.label("rewind-confirm", cx).as_deref(), Some("Open the new session"));
    b.click("rewind-here", cx);
    b.click("rewind-confirm", cx);
    assert_eq!(b.named.effects(), ["undo 3", "undo 2"]);
    assert_eq!(b.label("rewind-headline", cx).as_deref(), Some("Messages 2 and 3 undone"));
    assert!(b.draft(cx).starts_with("Deux."));
}

/// Un tour guidé deux fois : trois messages dans le fil, un seul bouton, sous celui qui a ouvert le
/// tour. Le panneau dit que les consignes partent aussi, et les rend sur demande.
#[gpui_kit::test]
async fn un_tour_guide_n_a_qu_un_bouton(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.named.guide(&b.mock, &b.id, 3, "Plus court.");
    b.named.guide(&b.mock, &b.id, 3, "Et en français.");
    b.named.guide(&b.mock, &b.id, 2, "Vite.");
    b.store.update(cx, |s, cx| s.load_transcript(&b.id, true, cx)).detach();
    b.settle(cx);
    let entries: Vec<(i64, String)> = b.store.read_with(cx, |s, _| {
        s.logs[&b.id].entries.iter().filter(|e| e.role == Role::User).map(|e| (e.seq, e.content.iter().find_map(|b| b.message_text()).unwrap_or_default().to_string())).collect()
    });
    assert_eq!(entries.len(), 6);
    let offered = |last: bool, cx: &mut TestAppContext| -> Vec<String> {
        entries.iter().filter(|(seq, _)| {
            let row = UserRow { id: format!("{seq}:0"), ts: 0, text: String::new(), quoted: None, origin: None };
            b.store.read_with(cx, |s, _| row_turn(s, &b.id, &row)).is_some_and(|(_, is_last)| is_last == last)
        }).map(|(_, text)| text.clone()).collect()
    };
    assert_eq!(offered(true, cx), ["Trois."]);
    assert_eq!(offered(false, cx), ["Un.", "Deux."]);

    b.click("rewind-undo", cx);
    let detail = b.label("rewind-detail", cx).unwrap();
    assert!(detail.contains("These 2 instructions go with message 3 — “Plus court.”, “Et en français.”"), "{detail}");
    b.click("rewind-confirm", cx);
    let detail = b.label("rewind-detail", cx).unwrap();
    assert!(detail.contains("You can add the instructions for message 3 — “Plus court.”, “Et en français.”"), "{detail}");
    assert_eq!(b.draft(cx), format!("Trois.\n\n{DRAFT}"));
    assert_eq!(b.label("rewind-guides", cx).as_deref(), Some("Add these instructions to the field"));
    b.click("rewind-guides", cx);
    assert_eq!(b.draft(cx), format!("Trois.\n\nPlus court.\n\nEt en français.\n\n{DRAFT}"));
    assert_eq!(b.label("rewind-guides", cx), None);

    b.click("rewind-to-1", cx);
    let detail = b.label("rewind-detail", cx).unwrap();
    assert!(detail.starts_with("The agent resumes from a summary without messages 1 and 2") && detail.contains("Instructions given during the later messages go too."), "{detail}");
}

/// Trois lignes à l'écran également quand deux consignes et le motif d'un refus se partagent
/// le panneau. Le détail reste lisible au clavier et par le lecteur d'écran.
#[gpui_kit::test]
async fn trois_lignes_et_le_detail_des_consignes(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    for guide in ["Reply POMME instead of POIRE.", "Use lowercase letters, without punctuation."] {
        b.named.guide(&b.mock, &b.id, 3, guide);
    }
    b.named.set_unrestorable(3, json!({"code": "checkpoint_missing", "reason": "host"}));
    b.store.update(cx, |s, cx| s.load_transcript(&b.id, true, cx)).detach();
    b.settle(cx);
    b.click("rewind-undo", cx);
    let height = |cx: &mut TestAppContext| cx.update_window(b.window, |_, w, cx| {
        w.render_frame(cx);
        w.find("rewind-detail").bounds().size.height
    }).unwrap();
    let detail = b.label("rewind-detail", cx).unwrap();
    assert!(detail.contains("POMME") && detail.contains("punctuation"), "{detail}");
    let closed = height(cx);
    assert!(closed <= px(3. * 18. + 2. * 2.), "{closed:?} pour {detail}");
    b.click("rewind-details", cx);
    assert!(height(cx) > closed);
    b.click("rewind-details", cx);
    assert_eq!(height(cx), closed);
    assert!(b.mock.calls_to(UNDO_METHOD).is_empty());
}

/// Une voie fermée dit pourquoi ; un refus s'explique ; une réponse perdue se vérifie.
#[gpui_kit::test]
async fn un_choix_ferme_un_refus_et_une_attente_s_expliquent(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.named.set_no_variant(Some(json!({"code": "no_commit", "reason": "host"})));
    b.named.set_files(3, &["a.txt"]);
    b.named.set_unrestorable(3, json!({"code": "files_protected", "reason": "host", "paths": [".env"]}));
    b.click("rewind-undo", cx);
    let detail = b.label("rewind-detail", cx).unwrap();
    assert!(detail.contains("no commit yet") && detail.contains(".env") && !detail.contains("host"), "{detail}");
    b.click("rewind-apart", cx);
    b.click("rewind-restore", cx);
    assert_eq!(b.label("rewind-confirm", cx).as_deref(), Some("Undo and keep my files"));

    b.named.next([NamedReply::Refused(json!({"code": "top_changed", "reason": "host", "top": 4}))]);
    b.click("rewind-confirm", cx);
    assert_eq!(b.label("rewind-headline", cx).as_deref(), Some("Nothing was changed"));
    assert!(b.label("rewind-detail", cx).unwrap().contains("its last message is another one now"));

    b.click("rewind-undo", cx);
    b.named.next([NamedReply::LostAfter]);
    b.named.set_unreadable(true);
    b.click("rewind-confirm", cx);
    assert_eq!(b.label("rewind-headline", cx).as_deref(), Some("No confirmation from the harness yet"));
    assert_eq!(b.label("rewind-close", cx), None);
    b.named.set_unreadable(false);
    b.click("rewind-check", cx);
    assert_eq!(b.label("rewind-headline", cx).as_deref(), Some("Message 3 undone"));
    assert_eq!(b.named.effects(), ["undo 3"]);
}

/// Pendant une réponse de l'agent, les boutons restent là, fermés, avec leur motif.
#[gpui_kit::test]
async fn pendant_un_tour_les_boutons_attendent(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.store.update(cx, |s, cx| {
        s.tasks[&b.id].state = TaskState::Running;
        cx.notify();
    });
    b.settle(cx);
    assert!(b.label("rewind-undo", cx).is_some());
    b.click("rewind-undo", cx);
    assert_eq!(b.label("rewind-headline", cx), None);
    assert!(b.mock.calls_to(HISTORY_METHOD).is_empty());
}

/// Annuler ramène, rétablir rend ce que le message avait écrit : chaque phrase nomme son message.
#[test]
fn ce_que_chaque_geste_fait_aux_fichiers() {
    let preview = |files: serde_json::Value, more: usize| -> RestorePreview { serde_json::from_value(json!({"moreFiles": more, "refused": null, "files": files})).unwrap() };
    let all = preview(json!([{"path": "lot.txt", "effect": "rewritten"}, {"path": "neuf.txt", "effect": "created"}, {"path": "vieux.txt", "effect": "removed"}]), 0);
    let both = |say: &dyn Fn() -> Option<String>| [Language::English, Language::French].map(|language| with_language(language, say).unwrap());
    assert_eq!(both(&|| reverts(3, &all)), [
        "Undoing message 3 reverts lot.txt, deletes vieux.txt and recreates neuf.txt.",
        "Annuler le message 3 ramène lot.txt à l’état d’avant, supprime vieux.txt et recrée neuf.txt.",
    ]);
    assert_eq!(both(&|| restores(2, &all)), [
        "With its files, message 2 restores lot.txt, neuf.txt and deletes vieux.txt again.",
        "Avec ses fichiers, le message 2 rétablit lot.txt, neuf.txt et supprime à nouveau vieux.txt.",
    ]);
    assert_eq!(reverts(3, &preview(json!([]), 0)), None);

    // Une longue liste reste sur sa ligne ; le survol la donne entière.
    let many: Vec<_> = (1..=7).map(|n| json!({"path": format!("{n}.txt"), "effect": "removed"})).collect();
    let many = preview(json!(many), 2);
    assert_eq!(reverts(3, &many).unwrap(), "Undoing message 3 deletes 1.txt, 2.txt, 3.txt, 4.txt, 5.txt and 2 more. 2 more files are not listed.");
    assert_eq!(all_files(&many).unwrap().lines().last(), Some("and 2 more"));
    assert_eq!(all_files(&all), None);
}

/// Deux messages annulés : le panneau dit que le second pourra être rétabli après le premier.
#[gpui_kit::test]
async fn le_message_suivant_a_retablir_s_annonce(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.click("rewind-to-2", cx);
    assert!(b.label("rewind-detail", cx).unwrap().contains("You can restore messages 2 and 3, one by one, until you send a new message."));
    b.click("rewind-confirm", cx);
    assert_eq!(b.label("rewind-redo", cx).as_deref(), Some("Restore message 2"));
    assert!(b.label("rewind-detail", cx).unwrap().contains("Message 3 can be restored next."));
    b.click("rewind-redo", cx);
    assert_eq!(b.label("rewind-redo", cx).as_deref(), Some("Restore message 3"));
    let detail = b.label("rewind-detail", cx).unwrap();
    assert!(detail.contains("through message 2."));
    assert!(!detail.contains("next") && !detail.contains("whole conversation"));
    let state = b.store.read_with(cx, |s, _| s.rewind(&b.id).unwrap().clone());
    assert!(both(&state)[1].lines.iter().any(|l| l.contains("jusqu’au message 2 inclus.")));
    b.click("rewind-redo", cx);
    assert!(b.label("rewind-detail", cx).unwrap().contains("whole conversation"));
}

fn both(state: &RewindState) -> [RewindModel; 2] {
    [Language::English, Language::French].map(|language| with_language(language, || rewind_model(state, true, &[4], |id| id.to_string()).unwrap()))
}

/// Chaque état se dit dans les deux langues ; aucun mot technique du protocole n'y paraît.
#[gpui_kit::test]
async fn chaque_etat_se_dit_dans_les_deux_langues(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.named.set_files(3, &["a.txt"]);
    b.named.set_files(2, &["b.txt"]);
    b.named.set_untracked(&["notes.txt"], &["notes.txt"]);
    let state = |cx: &mut TestAppContext| b.store.read_with(cx, |s, _| s.rewind(&b.id).unwrap().clone());
    let mut states = Vec::new();
    b.named.guide(&b.mock, &b.id, 2, "Vite.");
    b.store.update(cx, |s, cx| s.load_transcript(&b.id, true, cx)).detach();
    b.settle(cx);
    b.click("rewind-to-2", cx);
    states.push(state(cx));
    b.click("rewind-apart", cx);
    states.push(state(cx));
    b.click("rewind-here", cx);
    b.click("rewind-restore", cx);
    states.push(state(cx));
    // Le plus chargé : arrêt, consignes, fichiers et suite à rétablir.
    b.click("rewind-confirm", cx);
    let mut stopped = state(cx);
    let Some(RewindOutcome::Undone { stop, guides, receipts }) = &mut stopped.outcome else { panic!() };
    assert_eq!((guides.len(), receipts.len()), (1, 2));
    receipts[1].not_restored = Some(vec!["main.rs".into()]);
    *stop = Some(RewindStop::Refused(serde_json::from_value(json!({"code": "files_changed", "reason": "host", "top": 1, "paths": ["c.txt"]})).unwrap()));
    states.extend([state(cx), stopped]);
    b.click("rewind-redo-files", cx);
    states.push(state(cx));
    // Les deux choix fermés à la fois, chacun avec son motif.
    b.click("rewind-redo-files", cx);
    b.named.set_no_variant(Some(json!({"code": "no_commit", "reason": "host"})));
    b.named.set_unrestorable(3, json!({"code": "files_protected", "reason": "host", "top": 3, "paths": [".env"]}));
    b.click("rewind-undo", cx);
    states.push(state(cx));
    for (phase, outcome) in [
        (RewindPhase::Reading, None),
        (RewindPhase::Running { action: RewindAction::Undo, done: 1, total: 3 }, None),
        (RewindPhase::Running { action: RewindAction::Branch, done: 0, total: 1 }, None),
        (RewindPhase::Unconfirmed { reason: "x".into() }, None),
        (RewindPhase::Settled, Some(RewindOutcome::Branched { source: "S".into(), task_id: "N".into(), target: 1, after_response: false, left_out: vec!["notes.txt".into()], guides: vec!["Vite.".into()] })),
    ] {
        let mut state = RewindState::default();
        (state.phase, state.outcome) = (phase, outcome);
        states.push(state);
    }
    let shown = |model: &RewindModel| {
        let choices = model.routes.iter().chain(&model.files).map(|c| c.label.clone());
        let mut all = vec![model.headline.clone()];
        all.extend(model.lines.clone());
        all.extend(choices);
        all.extend(model.untracked.clone().map(|(head, _)| head));
        all.extend(model.actions.iter().map(|(_, label)| label.clone()));
        all
    };
    for state in &states {
        let [en, fr] = both(state);
        assert!(en.lines.len() <= LINES && fr.lines.len() <= LINES, "{:#?}", en.lines);
        let (en, fr) = (shown(&en), shown(&fr));
        assert_eq!(en.len(), fr.len());
        for (en, fr) in en.iter().zip(&fr) {
            assert_ne!(en, fr, "pas traduit");
            let said = format!("{en} {fr}").to_lowercase();
            for word in ["variant", "checkpoint", "fork", "recap", "worktree", "turn ", "idempot"] {
                assert!(!said.contains(word), "« {word} » dans {said}");
            }
            // « Put back » disait à la fois l'annulation et le rétablissement ; « remettre » aussi.
            let said = said.replace("go back to message", "");
            for word in [" back", "putting", "remis", "remet"] {
                assert!(!said.contains(word), "« {word} » dans {said}");
            }
            for sentence in said.split(". ") {
                assert!(!(sentence.contains("revert") && sentence.contains("restor")), "{sentence}");
                assert!(!(sentence.contains("ramen") && sentence.contains("rétabl")), "{sentence}");
            }
        }
    }
    // Un seul repère : le message choisi, comme dans le titre de la nouvelle session.
    assert_eq!(both(states.last().unwrap()).map(|model| model.headline), ["New session, from message 1", "Nouvelle session, depuis le message 1"]);
    // Les fichiers non suivis ne se choisissent que pour une nouvelle session.
    assert!(both(&states[0])[0].untracked.is_none() && both(&states[1])[0].untracked.is_some());
}
