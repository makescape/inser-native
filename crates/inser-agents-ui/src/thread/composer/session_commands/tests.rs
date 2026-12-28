use gpui_kit::{AnyWindowHandle, TestAppContext, test::TestWindowExt as _};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{
    Block, Entry, FORK_METHOD, FORK_RECEIPT_METHOD, HISTORY_METHOD, HarnessClient, MessageKind, REDO_METHOD, Role, UNDO_METHOD,
    mock::{MockHarness, MockOptions}, set_harness_client,
};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::review::{side::SideChats, tabs::{ReviewTab, ReviewTabs, active_tab}};
use inser_agents::store::{HarnessLink, View};
use serde_json::json;

use super::super::*;

const ID: &str = "desk-1795940000000-aaaaaa";

fn entry(seq: i64, turn: i64, role: Role, text: &str) -> Entry {
    Entry { v: 1, seq, ts_ms: seq, turn: Some(turn), role, message: None, content: vec![Block::text(text)], origin: None }
}

struct Panel(Entity<Composer>, Entity<crate::review::SideChat>);

impl Render for Panel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().flex().flex_col().size_full()
            .child(div().min_h_0().flex_1().child(self.1.clone()))
            .child(self.0.clone())
    }
}

struct Bench {
    window: AnyWindowHandle,
    composer: Entity<Composer>,
    store: Entity<AgentsStore>,
    mock: MockHarness,
}

impl Bench {
    fn new(cx: &mut TestAppContext) -> Self {
        let mock = MockHarness::new(MockOptions::instant());
        mock.set_override(HISTORY_METHOD, Some(std::sync::Arc::new(|_, _| {
            Box::pin(async { Ok(json!({"busy":false,"turns":[1,3],"files":["keep"]})) })
        })));
        cx.update(|cx| {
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
                s.rpc_protocol = Some(4);
                s.session_protocols.turn_history_protocol = Some(1);
                s.session_protocols.variant_fork_protocol = Some(1);
                s.harness_methods = Some([UNDO_METHOD, REDO_METHOD, HISTORY_METHOD, FORK_METHOD, FORK_RECEIPT_METHOD]
                    .into_iter().map(str::to_string).collect());
                s.view = View::Sessions;
                s.panes = vec![ID.into()];
                s.tasks.insert(ID.into(), serde_json::from_value(json!({"taskId":ID, "repo":"/test/api", "engine":"codex","state":"idle"})).unwrap());
                s.models.insert("codex".into(), vec![]);
                s.meta.entry(ID.into()).or_default().mode = Some(PermissionMode::Auto);
                let log = s.logs.entry(ID.into()).or_default();
                log.loaded = true;
                log.entries = vec![
                    entry(1, 1, Role::User, "Un ?"), entry(2, 1, Role::Assistant, "JADE"),
                    entry(5, 3, Role::User, "Trois ?"), entry(6, 3, Role::Assistant, "JADE"),
                    entry(7, 3, Role::Tool, "outil"),
                ];
                s
            });
            AgentsStore::set_global(cx, store.clone());
            let (window, panel) = gpui_kit::open_window(Default::default(), cx, |w, cx| {
                let composer = cx.new(|cx| Composer::new(ID, w, cx));
                let side = cx.new(|cx| crate::review::SideChat::new(ID, w, cx));
                cx.new(|_| Panel(composer, side))
            }).unwrap();
            Self { window, composer: panel.read(cx).0.clone(), store, mock }
        })
    }

    fn frame(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App)) {
        cx.run_until_parked();
        cx.update_window(self.window, |_, w, cx| {
            w.render_frame(cx);
            w.render_frame(cx);
            f(w, cx);
        }).unwrap();
        cx.run_until_parked();
    }

    fn type_command(&self, text: &str, cx: &mut TestAppContext) {
        self.frame(cx, |w, cx| {
            w.focus(&self.composer.focus_handle(cx), cx);
            w.input(text, cx);
        });
    }

    fn no_send(&self, cx: &mut TestAppContext) {
        for method in ["harness_send", "harness_send_fresh", "harness_start", "harness_resume", FORK_METHOD, "harness_fork_conversation", "harness_steer", "harness_interrupt"] {
            assert!(self.mock.calls_to(method).is_empty(), "{method}");
        }
        assert!(self.store.read_with(cx, |s, _| s.queues.is_empty() && s.tasks.len() == 1));
    }
}

#[gpui_kit::test]
fn dev_ins_231_bande_et_action_a_petites_largeurs_avec_reception_inconnue(cx: &mut TestAppContext) {
    use super::{FreshState, fresh_banner};
    use inser_core::i18n::{Language, with_language};
    use std::cell::Cell;

    struct Banner(FreshState, Rc<Cell<usize>>);
    impl Render for Banner {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let count = self.1.clone();
            fresh_banner(self.0, w.viewport_size().width, ThreadTheme::get(cx), move |_, _| count.set(count.get() + 1))
        }
    }

    let clicks = Rc::new(Cell::new(0));
    let (window, view) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| Banner(FreshState::Armed, clicks.clone()))).unwrap()
    });
    for (state, lang, width, expected, label) in [
        (FreshState::Armed, Language::English, 760., "thread and files", Some("Keep context")),
        (FreshState::Armed, Language::French, 310., "fil et les fichiers", Some("Garder le contexte")),
        (FreshState::Sending, Language::French, 310., "Envoi", None),
        (FreshState::Uncertain, Language::French, 310., "Vérifie le fil", Some("Renoncer à réessayer")),
        (FreshState::Uncertain, Language::English, 760., "Check the thread", Some("Stop retrying")),
    ] {
        with_language(lang, || {
            cx.simulate_window_resize(window, gpui_kit::size(px(width), px(350.)));
            view.update(cx, |v, cx| { v.0 = state; cx.notify(); });
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                let info = w.find("composer-fresh-context");
                assert!(info.label().unwrap().contains(expected), "{:?}", info.label());
                assert!(info.bounds().left() >= px(0.) && info.bounds().right() <= px(width));
                if let Some(label) = label {
                    let button = w.find("composer-keep-context");
                    assert_eq!(button.label(), Some(label));
                    assert!(button.bounds().left() >= px(0.) && button.bounds().right() <= px(width));
                    if lang == Language::English {
                        w.press("tab", cx);
                        assert_eq!(w.find("composer-keep-context").focused(), Some(true));
                        w.press("enter", cx);
                    } else {
                        w.click("composer-keep-context", cx);
                    }
                } else {
                    assert!(w.try_find("composer-keep-context").is_none());
                }
            }).unwrap();
        });
    }
    assert_eq!(clicks.get(), 4);
}

#[gpui_kit::test]
fn dev_ins_231_un_nouveau_tour_une_piece_ou_une_correction_interdisent_l_armement(cx: &mut TestAppContext) {
    use inser_agents::compose::drafts::{Draft, DraftFile};

    let b = Bench::new(cx);
    b.type_command("/clear", cx);
    b.store.update(cx, |s, cx| {
        s.logs.get_mut(ID).unwrap().entries.push(entry(8, 4, Role::User, "Autre tour"));
        cx.notify();
    });
    b.frame(cx, |w, cx| w.press("enter", cx));
    b.frame(cx, |w, cx| {
        assert!(w.find("goal-refusal").label().unwrap_or_default().contains("changed"));
        assert_eq!(b.composer.read(cx).text(cx), "/clear");
    });
    let drafts = cx.update(DraftsStore::global);
    let draft = Draft {
        text: "/CLEAR".into(),
        files: vec![DraftFile { name: "note.txt".into(), size: 2, content: "ok".into() }],
    };
    drafts.update(cx, |d, cx| d.set_draft(ID, draft.clone(), cx));
    b.frame(cx, |w, cx| w.press("enter", cx));
    assert_eq!(drafts.read_with(cx, |d, _| d.draft(ID)), draft);
    b.frame(cx, |w, _| assert!(w.try_find("goal-refusal").is_some()));
    drafts.update(cx, |d, cx| {
        d.mark_correction(ID, "correction");
        d.set_draft(ID, Draft::text("/clear"), cx);
    });
    b.frame(cx, |w, cx| w.press("enter", cx));
    b.frame(cx, |w, cx| {
        let text = b.composer.read(cx).text(cx);
        assert_eq!(text.trim(), "/clear");
        assert_eq!(drafts.read(cx).correction_id(ID), Some("correction"));
        assert!(w.try_find("goal-refusal").is_some());
    });
    b.no_send(cx);
}

#[gpui_kit::test]
async fn dev_ins_231_sans_preuve_d_origine_aucun_repli_et_annuler_garde_le_texte(cx: &mut TestAppContext) {
    let b = Bench::new(cx);
    // Même banc que les autres commandes. Le journal de ce fil n’existe pas :
    // il permet de vérifier le refus avant toute tentative de transmission.
    let connected = b.store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    connected.await;
    b.store.update(cx, |s, cx| {
        s.rpc_protocol = Some(4);
        s.session_protocols.fresh_context_protocol = Some(1);
        s.harness_methods = Some(["harness_send_fresh".to_string()].into());
        s.view = View::Sessions;
        s.panes = vec![ID.into()];
        s.tasks.clear();
        s.tasks.insert(ID.into(), serde_json::from_value(json!({
            "taskId":ID, "repo":"/test/api", "engine":"claude", "state":"idle", "isolation":"kernel"
        })).unwrap());
        s.models.insert("claude".into(), vec![]);
        s.meta.entry(ID.into()).or_default().mode = Some(PermissionMode::Auto);
        let log = s.logs.entry(ID.into()).or_default();
        log.loaded = true;
        log.entries = vec![entry(1, 1, Role::User, "Un ?"), entry(2, 1, Role::Assistant, "JADE")];
        cx.notify();
    });
    b.type_command("/ClEaR", cx);
    b.frame(cx, |w, cx| w.press("enter", cx));
    b.frame(cx, |w, cx| {
        assert!(b.store.read(cx).fresh_context_armed(ID), "{:?}", b.composer.read(cx).refusal);
        assert_eq!(b.composer.read(cx).text(cx), "");
        assert_eq!(w.find("composer-keep-context").label(), Some("Keep context"));
        assert!(b.composer.focus_handle(cx).is_focused(w));
        w.input("Nouveau texte", cx);
    });
    b.frame(cx, |w, cx| w.press("enter", cx));
    b.frame(cx, |w, cx| {
        assert!(w.find("goal-refusal").label().unwrap_or_default().contains("not verified"));
        assert_eq!(b.composer.read(cx).text(cx), "Nouveau texte");
        w.click("composer-keep-context", cx);
    });
    b.frame(cx, |w, cx| {
        assert!(!b.store.read(cx).fresh_context_armed(ID));
        assert!(w.try_find("composer-fresh-context").is_none());
        assert_eq!(b.composer.read(cx).text(cx), "Nouveau texte");
        assert_eq!(DraftsStore::global(cx).read(cx).draft(ID).text, "Nouveau texte");
        assert!(b.composer.focus_handle(cx).is_focused(w));
        b.composer.update(cx, |c, cx| c.set_text("/cl", Some(3), w, cx));
    });
    b.frame(cx, |w, cx| w.click(r#"Name("mentions")-c:clear"#, cx));
    b.frame(cx, |w, cx| {
        assert!(b.store.read(cx).fresh_context_armed(ID));
        assert_eq!(b.composer.read(cx).text(cx), "");
        assert!(b.composer.focus_handle(cx).is_focused(w));
        w.input("/btw Prune", cx);
    });
    b.frame(cx, |w, cx| w.click("composer-send", cx));
    b.frame(cx, |w, cx| {
        assert!(b.store.read(cx).fresh_context_armed(ID));
        assert!(w.try_find("goal-refusal").is_some());
        assert_eq!(b.composer.read(cx).text(cx), "/btw Prune");
        assert!(SideChats::global(cx).read(cx).draft(ID).is_empty());
    });
    b.no_send(cx);
}

#[gpui_kit::test]
fn dev_ins_231_le_champ_suit_la_validation_du_brouillon_par_le_store(cx: &mut TestAppContext) {
    let b = Bench::new(cx);
    b.type_command("Message admis", cx);
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| d.set_draft(ID, empty_draft(), cx));
    b.frame(cx, |w, cx| {
        assert_eq!(b.composer.read(cx).text(cx), "");
        assert!(b.composer.focus_handle(cx).is_focused(w));
        w.input("Nouveau texte", cx);
    });
    b.frame(cx, |_, cx| {
        assert_eq!(b.composer.read(cx).text(cx), "Nouveau texte");
        assert_eq!(drafts.read(cx).draft(ID).text, "Nouveau texte");
    });
    b.no_send(cx);
}

#[gpui_kit::test]
fn dev_ins_231_clear_ne_devient_jamais_une_consigne_ou_un_message_en_file(cx: &mut TestAppContext) {
    let b = Bench::new(cx);
    b.store.update(cx, |s, cx| {
        s.tasks.get_mut(ID).unwrap().state = TaskState::Running;
        cx.notify();
    });
    b.type_command("/clear", cx);
    b.frame(cx, |w, cx| {
        w.press("secondary-enter", cx);
        assert_eq!(b.composer.read(cx).text(cx).trim(), "/clear");
        b.composer.update(cx, |c, cx| {
            c.set_text("/clear", Some(6), w, cx);
            c.send("/goal Ancien objectif".into(), true, w, cx);
            assert_eq!(c.text(cx), "/clear");
        });
    });
    for action in [ComposerChoice::Queue, ComposerChoice::Guide, ComposerChoice::Interrupt] {
        b.frame(cx, |w, cx| {
            let epoch = b.store.read(cx).epoch;
            b.composer.update(cx, |c, cx| c.during_turn(action, Some(3), epoch, w, cx));
            assert_eq!(b.composer.read(cx).text(cx), "/clear");
            assert!(b.composer.read(cx).refusal.is_some());
        });
    }
    b.no_send(cx);
}

#[gpui_kit::test]
fn dev_ins_231_suggestion_ou_bouton_expliquent_le_refus_sur_un_ancien_hote(cx: &mut TestAppContext) {
    let b = Bench::new(cx);
    for (text, button) in [("/cl", r#"Name("mentions")-c:clear"#), ("/CLEAR", "composer-send")] {
        b.frame(cx, |w, cx| {
            w.focus(&b.composer.focus_handle(cx), cx);
            b.composer.update(cx, |c, cx| c.set_text(text, Some(text.len()), w, cx));
        });
        b.frame(cx, |w, cx| {
            if button == "composer-send" {
                w.press("escape", cx);
                assert_eq!(w.find(button).label(), Some("Start with fresh context (Enter)"));
            }
            w.click(button, cx);
        });
        b.frame(cx, |w, cx| {
            assert_eq!(b.composer.read(cx).text(cx), text);
            assert!(w.try_find("goal-refusal").is_some());
            assert!(w.try_find("composer-fresh-context").is_none());
        });
    }
    b.no_send(cx);
}

#[gpui_kit::test]
fn dev_ins_231_clear_refuse_reste_dans_le_champ_sans_envoi(cx: &mut TestAppContext) {
    let b = Bench::new(cx);
    for (text, click) in [("/CLEAR question", false), ("/clear /wt", true), ("/cLeAr", false)] {
        b.frame(cx, |w, cx| {
            w.focus(&b.composer.focus_handle(cx), cx);
            b.composer.update(cx, |c, cx| c.set_text(text, Some(text.len()), w, cx));
            w.render_frame(cx);
            if click { w.click("composer-send", cx) } else { w.press("enter", cx) }
        });
        b.frame(cx, |w, cx| {
            assert_eq!(b.composer.read(cx).text(cx), text);
            let refusal = w.find("goal-refusal");
            if text.contains(' ') {
                assert!(refusal.label().unwrap_or_default().contains("/clear takes no arguments"), "{text}");
            }
            assert!(w.try_find("composer-fresh-context").is_none());
        });
    }
    b.no_send(cx);
}

#[gpui_kit::test]
fn dev_ins_218_fork_entree_retient_la_derniere_reponse_exacte_sans_creation(cx: &mut TestAppContext) {
    let b = Bench::new(cx);
    b.type_command("/FoRk", cx);
    b.frame(cx, |w, cx| w.press("enter", cx));
    b.no_send(cx);
    assert_eq!(b.mock.calls_to(HISTORY_METHOD).len(), 1);
    b.frame(cx, |_, cx| {
        let request = b.store.read(cx).rewind(ID).unwrap();
        assert!(request.after_response());
        assert_eq!(request.anchor(), Some(3));
        assert_eq!(request.target.as_ref().unwrap().text, "JADE");
        assert_eq!(b.composer.read(cx).text(cx), "");
    });
}

#[gpui_kit::test]
fn dev_ins_218_btw_transfere_la_question_au_chat_monte_et_lui_rend_le_focus(cx: &mut TestAppContext) {
    let b = Bench::new(cx);
    b.type_command("/btw Comment faire ?", cx);
    b.frame(cx, |w, cx| w.press("enter", cx));
    b.frame(cx, |w, cx| {
        assert_eq!(active_tab(&ReviewTabs::global(cx).read(cx).tabs(ID)), &ReviewTab::Side);
        assert!(b.store.read(cx).context_open);
        assert_eq!(b.composer.read(cx).text(cx), "");
        assert_eq!(SideChats::global(cx).read(cx).draft(ID), "Comment faire ?");
        w.input(" Ici.", cx);
    });
    b.frame(cx, |_, cx| assert_eq!(SideChats::global(cx).read(cx).draft(ID), "Comment faire ? Ici."));
    b.no_send(cx);
}

#[gpui_kit::test]
fn dev_ins_218_clic_side_retrouve_le_brouillon_sans_le_remplacer(cx: &mut TestAppContext) {
    let b = Bench::new(cx);
    let chats = cx.update(SideChats::global);
    chats.update(cx, |side, _| side.set_draft(ID, "Orange".into()));
    b.type_command("/si", cx);
    b.frame(cx, |w, cx| w.click(r#"Name("mentions")-c:side"#, cx));
    b.frame(cx, |w, cx| {
        assert!(b.store.read(cx).context_open);
        assert_eq!(b.composer.read(cx).text(cx), "");
        w.input(" et pomme", cx);
    });
    assert_eq!(chats.read_with(cx, |c, _| c.draft(ID).to_owned()), "Orange et pomme");
    b.no_send(cx);
}

#[gpui_kit::test]
fn dev_ins_218_refus_preservent_les_deux_brouillons_apres_echap(cx: &mut TestAppContext) {
    let b = Bench::new(cx);
    let chats = cx.update(SideChats::global);
    chats.update(cx, |side, _| side.set_draft(ID, "Pomme".into()));
    for text in ["/side Abricot", "/fork autre chose", "/fork"] {
        b.store.update(cx, |s, _| s.logs.get_mut(ID).unwrap().entries[3].message = Some(MessageKind::Progress));
        b.frame(cx, |w, cx| {
            w.focus(&b.composer.focus_handle(cx), cx);
            b.composer.update(cx, |c, cx| c.set_text(text, Some(text.len()), w, cx));
            w.press("escape", cx);
            w.press("enter", cx);
        });
        b.frame(cx, |w, cx| {
            assert_eq!(b.composer.read(cx).text(cx), text);
            assert!(w.try_find("goal-refusal").is_some());
            assert_eq!(chats.read(cx).draft(ID), "Pomme");
            assert!(b.store.read(cx).rewind(ID).is_none());
        });
    }
    b.no_send(cx);
}

#[gpui_kit::test]
fn dev_ins_218_en_bash_tab_prepare_un_nouveau_chat_sans_affecter_le_precedent(cx: &mut TestAppContext) {
    let b = Bench::new(cx);
    let old = "desk-1795940000009-aaaaaa";
    b.store.update(cx, |s, cx| {
        s.bash = true;
        s.harness_methods = None;
        s.tasks.get_mut(ID).unwrap().engine = "claude-bash".into();
        s.tasks.insert(old.into(), serde_json::from_value(json!({"taskId":old, "repo":"/test/api", "engine":"claude-bash","state":"idle"})).unwrap());
        s.catalog.entry(old.into()).or_default().side = Some(ID.into());
        cx.notify();
    });
    let chats = cx.update(SideChats::global);
    chats.update(cx, |c, _| c.set_draft(old, "Brouillon du chat précédent".into()));
    b.type_command("/SIDE", cx);
    b.frame(cx, |w, cx| {
        assert!(ReviewTab::Side.offered(cx));
        assert_eq!(chats.read(cx).current(ID, b.store.read(cx)).as_deref(), Some(old));
        w.press("tab", cx);
    });
    b.frame(cx, |w, cx| {
        assert_eq!(chats.read(cx).previous(ID, b.store.read(cx)), Some(old), "{:?}", b.composer.read(cx).refusal);
        assert!(chats.read(cx).current(ID, b.store.read(cx)).is_none());
        assert_eq!(b.composer.read(cx).text(cx), "");
        w.input("Nouveau", cx);
    });
    chats.read_with(cx, |c, _| {
        assert_eq!(c.draft(ID), "Nouveau");
        assert_eq!(c.draft(old), "Brouillon du chat précédent");
    });
    assert!(b.mock.calls_to("harness_send").is_empty() && b.mock.calls_to("harness_start").is_empty());
}

#[gpui_kit::test]
fn dev_ins_218_une_commande_perimee_ne_suit_pas_un_autre_fil_ou_une_autre_reponse(cx: &mut TestAppContext) {
    let b = Bench::new(cx);
    for (reason, command) in [("réponse", "/fork"), ("profil", "/side Texte"), ("dossier", "/btw Texte"), ("client", "/fork")] {
        b.frame(cx, |w, cx| {
            w.focus(&b.composer.focus_handle(cx), cx);
            b.composer.update(cx, |c, cx| c.set_text(command, Some(command.len()), w, cx));
        });
        b.store.update(cx, |s, cx| {
            match reason {
                "réponse" => s.logs.get_mut(ID).unwrap().entries[3].content = vec![Block::text("JAUNE")],
                "profil" => s.epoch += 1,
                "dossier" => s.tasks.get_mut(ID).unwrap().repo = "/autre".into(),
                _ => set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant())))),
            }
            cx.notify();
        });
        b.frame(cx, |w, cx| w.press("enter", cx));
        b.frame(cx, |_, cx| {
            assert_eq!(b.composer.read(cx).text(cx), command, "{reason}");
            assert!(b.composer.read(cx).refusal.is_some());
            assert!(b.store.read(cx).rewind(ID).is_none());
            assert!(SideChats::global(cx).read(cx).draft(ID).is_empty());
        });
    }
    b.no_send(cx);
}

#[gpui_kit::test]
fn dev_ins_218_bouton_sans_protocole_refuse_fork_meme_si_la_reponse_existe(cx: &mut TestAppContext) {
    let b = Bench::new(cx);
    b.store.update(cx, |s, _| s.session_protocols.variant_fork_protocol = None);
    b.type_command("/fork", cx);
    b.frame(cx, |w, cx| {
        w.press("escape", cx);
        assert_eq!(w.find("composer-send").label(), Some("Fork from the last reply (Enter)"));
        w.click("composer-send", cx);
    });
    b.frame(cx, |w, cx| {
        assert_eq!(b.composer.read(cx).text(cx), "/fork");
        assert!(w.find("goal-refusal").label().unwrap_or_default().contains("cannot fork"));
    });
    b.no_send(cx);
}

#[gpui_kit::test]
fn dev_ins_218_question_et_draft_du_fil_restent_separes_si_piece_jointe(cx: &mut TestAppContext) {
    use inser_agents::compose::drafts::{Draft, DraftFile};
    let b = Bench::new(cx);
    let draft = Draft {
        text: "/side Vérifier ?".into(),
        files: vec![DraftFile { name: "note.txt".into(), size: 2, content: "ok".into() }],
    };
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| d.set_draft(ID, draft.clone(), cx));
    b.frame(cx, |w, cx| {
        w.focus(&b.composer.focus_handle(cx), cx);
        w.press("enter", cx);
    });
    b.frame(cx, |_, cx| {
        assert_eq!(drafts.read(cx).draft(ID), draft);
        assert!(b.composer.read(cx).refusal.is_some());
        assert!(SideChats::global(cx).read(cx).draft(ID).is_empty());
    });
    b.no_send(cx);
}
