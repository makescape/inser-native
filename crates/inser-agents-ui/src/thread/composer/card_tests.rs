use super::*;
use gpui_kit::{AnyWindowHandle, Bounds, TestAppContext, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
use inser_agents::compose::drafts::{Draft, saved::{DraftAction, SavedDrafts}};
use inser_agents::harness::{Changes, HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
use inser_agents::store::ChangesSlot;
use inser_core::i18n::{Language, with_language};
use crate::thread::ThreadView;

const FILE: &str = "tarifs printemps.py";

fn diff() -> Changes {
    serde_json::from_value(serde_json::json!({
        "state":"ready","repo":"/r","base":"0000000aaa","checkpoint":"1111111bbb",
        "files":[{"path":FILE,"status":"M","binary":false,"add":3,"del":0,
            "lines":[{"kind":"+","b":1,"text":"fraise = 2"},{"kind":"+","b":2,"text":"poire = 4"},{"kind":"+","b":3,"text":"figue = 6"}]}]
    })).unwrap()
}

async fn setup(cx: &mut TestAppContext) -> (Entity<DraftsStore>, DraftScope) {
    let drafts = super::tests::setup_composer(cx);
    let store = cx.update(|cx| {
        set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
        AgentsStore::global(cx)
    });
    let connected = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    connected.await;
    let scope = store.update(cx, |s, _| {
        s.tasks.insert("a".into(), serde_json::from_value(serde_json::json!({
            "taskId":"a","repo":"/r","engine":"codex","state":"idle"
        })).unwrap());
        s.models.insert("codex".into(), vec![]);
        s.logs.entry("a".into()).or_default().loaded = true;
        s.changes.insert("a".into(), ChangesSlot::Ready { data: diff() });
        s.saved_draft_scope("a").unwrap()
    });
    drafts.update(cx, |d, cx| d.load(cx));
    (drafts, scope)
}

fn open(cx: &mut App) -> (AnyWindowHandle, Entity<ThreadView>) {
    open_size(cx, 360., 440.)
}

fn open_size(cx: &mut App, width: f32, height: f32) -> (AnyWindowHandle, Entity<ThreadView>) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(width), px(height)) })),
        ..Default::default()
    };
    gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| ThreadView::new("a", w, cx))).unwrap()
}

#[gpui_kit::test]
async fn dev_ins_223_s48_deux_phrases_courtes_d_un_brouillon_avec_remarque(cx: &mut TestAppContext) {
    let (drafts, scope) = setup(cx).await;
    let message = "Lecture CANNELLE pour le calcul.";
    let comment = "Vérifie le nom cumul pour MENTHE.";
    drafts.update(cx, |d, cx| {
        d.set_draft("a", Draft::text(message), cx);
        d.add_note(&scope, 0, &diff(), FILE, (0,0), comment, cx).unwrap();
        let list = SavedDrafts::read(&scope, cx).unwrap();
        d.change_saved_drafts(&list, d.draft_stamp("a"), DraftAction::Save, cx).unwrap();
    });
    let (window, _) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("composer-saved", cx);
        w.render_frame(cx);
        w.click("saved-draft-preview-0", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        for language in [Language::French, Language::English] {
            with_language(language, || {
                w.render_frame(cx);
                let detail = w.find("saved-draft-detail");
                let label = detail.label().unwrap();
                assert!(label.contains(message) && label.contains(comment) && !label.contains('…'), "{label}");
                assert!(detail.visible() && detail.bounds().bottom() <= w.find("saved-draft-take").bounds().top());
            });
        }
        assert!(!drafts.read(cx).has_draft("a"));
        assert_eq!(SavedDrafts::read(&scope, cx).unwrap().entries.len(), 1);
    }).unwrap();
}

#[gpui_kit::test]
async fn dev_ins_223_s55_la_liste_et_chaque_action_distinguent_les_deux_fins(cx: &mut TestAppContext) {
    let (drafts, scope) = setup(cx).await;
    let before = drafts.update(cx, |d, cx| {
        for text in ["Ajoute BASILIC à la réponse.".into()].into_iter().chain(["AMBRE", "VIOLET"].map(|end| format!(
            "Vérifie uniquement la fonction de calcul dans le fichier de recette et conserve la mise en forme du document. TOKEN=secret123456 Puis réponds {end}."
        ))) {
            d.set_draft("a", Draft::text(text), cx);
            let list = SavedDrafts::read(&scope, cx).unwrap();
            d.change_saved_drafts(&list, d.draft_stamp("a"), DraftAction::Save, cx).unwrap();
        }
        d.reset(cx);
        d.load(cx);
        let list = SavedDrafts::read(&scope, cx).unwrap();
        assert_eq!(list.entries[0].preview, list.entries[1].preview);
        assert!(!list.entries[0].preview.contains("VIOLET"));
        list
    });
    for (width, height) in [(640.,900.), (360.,440.)] {
        let (window, _) = cx.update(|cx| open_size(cx, width, height));
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click("composer-saved", cx);
            w.render_frame(cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            for language in [Language::French, Language::English] {
                with_language(language, || {
                    w.render_frame(cx);
                    for (i, end) in ["VIOLET.", "AMBRE.", "BASILIC"].iter().enumerate() {
                        for action in ["preview", "restore", "remove"] {
                            let button = w.find(SharedString::from(format!("saved-draft-{action}-{i}")));
                            let label = button.label().unwrap();
                            assert!(label.contains(end) && !label.contains("secret123456"), "{label}");
                            if i == 2 { assert!(!label.contains('…')); }
                            assert!(button.visible() && button.bounds().size.width > px(0.));
                        }
                    }
                });
            }
            assert!(!drafts.read(cx).has_draft("a"));
            assert!(AgentsStore::global(cx).read(cx).queues.is_empty());
            assert_eq!(SavedDrafts::read(&scope, cx).unwrap(), before);
        }).unwrap();
    }
}

#[gpui_kit::test]
async fn dev_ins_223_s55_fermeture_et_remplacement_pendant_les_lectures(cx: &mut TestAppContext) {
    let (drafts, scope) = setup(cx).await;
    let save = |d: &mut DraftsStore, end: &str, cx: &mut Context<DraftsStore>| {
        d.set_draft("a", Draft::text(format!("{} {end}", "s".repeat(104))), cx);
        let list = SavedDrafts::read(&scope, cx).unwrap();
        d.change_saved_drafts(&list, d.draft_stamp("a"), DraftAction::Save, cx).unwrap();
    };
    drafts.update(cx, |d, cx| {
        save(d, "AMBRE", cx);
        save(d, "VIOLET", cx);
    });
    let (window, _) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("composer-saved", cx);
        w.render_frame(cx);
        w.click("saved-draft-close", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("saved-draft-preview-0").is_none());
        w.click("composer-saved", cx);
        w.render_frame(cx);
        drafts.update(cx, |d, cx| {
            let list = SavedDrafts::read(&scope, cx).unwrap();
            d.change_saved_drafts(&list, d.draft_stamp("a"), DraftAction::Remove(list.entries[0].id), cx).unwrap();
            save(d, "BLEU", cx);
        });
        w.render_frame(cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let button = w.find("saved-draft-preview-0");
        let label = button.label().unwrap();
        assert!(label.contains("BLEU") && !label.contains("VIOLET"), "{label}");
        assert!(w.find("saved-draft-preview-1").label().unwrap().contains("AMBRE"));
        assert!(!drafts.read(cx).has_draft("a"));
    }).unwrap();
}

#[gpui_kit::test]
async fn dev_ins_223_anciens_brouillons_meme_debut_fin_visible_et_cible_confirmee(cx: &mut TestAppContext) {
    let (drafts, scope) = setup(cx).await;
    let text = |end: &str| format!("{} TOKEN=secret123456 🫐 {end}", "é".repeat(104));
    drafts.update(cx, |d, cx| {
        for end in ["AMBRE", "VIOLET"] {
            d.set_draft("a", Draft::text(text(end)), cx);
            let list = SavedDrafts::read(&scope, cx).unwrap();
            d.change_saved_drafts(&list, d.draft_stamp("a"), DraftAction::Save, cx).unwrap();
        }
        d.reset(cx);
        d.load(cx);
        let list = SavedDrafts::read(&scope, cx).unwrap();
        assert_eq!(list.entries[0].preview, list.entries[1].preview);
    });
    let (window, _) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("composer-saved", cx);
        w.render_frame(cx);
        for action in ["restore", "remove"] {
            let left = w.find(SharedString::from(format!("saved-draft-{action}-0")));
            let right = w.find(SharedString::from(format!("saved-draft-{action}-1")));
            assert_ne!(left.label(), right.label(), "{action}");
            assert!(left.visible() && right.visible());
            let dock = w.find("thread-dock").bounds();
            assert!(dock.left() <= left.bounds().left() && left.bounds().right() <= dock.right());
            assert!(left.bounds().bottom() <= right.bounds().top());
        }
        w.click("saved-draft-remove-1", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let detail = w.find("saved-draft-detail");
        assert!(detail.visible());
        let label = detail.label().unwrap();
        assert!(label.contains("AMBRE") && !label.contains("secret123456") && !label.contains("VIOLET"));
        assert!(w.find("saved-draft-delete").label().unwrap().contains('2'));
        assert!(w.find("saved-draft-delete").visible());
        assert!(detail.bounds().bottom() <= w.find("saved-draft-delete").bounds().top());
        assert!(w.find("saved-draft-delete").bounds().right() < w.find("saved-draft-cancel").bounds().left());
        w.click("saved-draft-cancel", cx);
        w.render_frame(cx);
        w.click("saved-draft-restore-0", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(!drafts.read(cx).has_draft("a"));
        assert!(w.find("saved-draft-detail").label().unwrap().contains("VIOLET"));
        w.click("saved-draft-take", cx);
    }).unwrap();
    cx.run_until_parked();
    assert_eq!(drafts.read_with(cx, |d, _| d.draft("a").text), text("VIOLET"));
    cx.update(|cx| {
        assert_eq!(SavedDrafts::read(&scope, cx).unwrap().entries.len(), 1);
        assert!(AgentsStore::global(cx).read(cx).queues.is_empty());
    });
}

#[gpui_kit::test]
async fn dev_ins_88_s48_rattachement_et_edition_restent_dans_la_carte(cx: &mut TestAppContext) {
    let (drafts, scope) = setup(cx).await;
    drafts.update(cx, |d, cx| {
        for i in 0..3 {
            d.add_note(&scope, d.excerpts_version("a"), &diff(), FILE, (i,i), "Relire", cx).unwrap();
        }
    });
    cx.update(|cx| AgentsStore::global(cx).update(cx, |s, _| {
        let mut data = diff();
        data.checkpoint = Some("2222222ccc".into());
        s.changes.insert("a".into(), ChangesSlot::Ready { data });
    }));
    for (width, height) in [(640.,900.), (360.,440.), (260.,440.)] {
        let (window, view) = cx.update(|cx| open_size(cx, width, height));
        cx.update_window(window, |_, w, cx| {
            for language in [Language::French, Language::English] {
                with_language(language, || {
                    w.render_frame(cx);
                    w.focus(&view.read(cx).composer().focus_handle(cx), cx);
                    w.press("shift-tab", cx);
                    w.render_frame(cx);
                    let dock = w.find("thread-dock").bounds();
                    let card = w.find("note-n3").bounds();
                    let verify = |action: &str, pos: Bounds<gpui_kit::Pixels>| {
                        assert!(pos.left() >= card.left() + px(3.) && pos.right() <= card.right() - px(3.),
                            "{action} à {width} : {pos:?} déborde de {card:?}");
                        assert!(pos.top() >= dock.top() && pos.bottom() <= dock.bottom(),
                            "{action} à {width} : {pos:?} hors du volet {dock:?}");
                    };
                    let attach = w.find(("note-reattach", 2usize));
                    assert_eq!(attach.focused(), Some(true));
                    verify("Rattacher", attach.bounds());
                    assert!(attach.visible(), "Rattacher à {width}, {:?} dans {dock:?}", attach.bounds());
                    let notice = w.find(("note-detached", 2usize)).bounds();
                    verify("Avis", notice);
                    assert!(notice.right() < attach.bounds().left() || notice.bottom() < attach.bounds().top());
                    w.press("shift-tab", cx);
                    w.press("shift-tab", cx);
                    assert_eq!(w.find(("note-edit", 2usize)).focused(), Some(true));
                    w.press("enter", cx);
                    w.render_frame(cx);
                    w.press("tab", cx);
                    w.render_frame(cx);
                    let cancel = w.find(("note-edit-cancel", 2usize));
                    assert_eq!(cancel.focused(), Some(true));
                    assert!(cancel.visible(), "Annuler à {width}, {:?} dans {dock:?}", cancel.bounds());
                    let cancel = cancel.bounds();
                    verify("Annuler", cancel);
                    w.press("tab", cx);
                    w.render_frame(cx);
                    let save = w.find(("note-edit-save", 2usize));
                    assert_eq!(save.focused(), Some(true));
                    verify("Garder", save.bounds());
                    assert!(save.visible(), "Garder à {width}, {:?} dans {dock:?}", save.bounds());
                    assert!(cancel.right() < save.bounds().left() || cancel.bottom() < save.bounds().top());
                    w.press("shift-tab", cx);
                    w.press("space", cx);
                    w.render_frame(cx);
                    assert_eq!(w.find("note-n3").focused(), Some(true));
                });
            }
        }).unwrap();
    }
}

#[gpui_kit::test]
async fn dev_ins_223_reprise_directe_du_brouillon_court_identifie(cx: &mut TestAppContext) {
    let (drafts, scope) = setup(cx).await;
    drafts.update(cx, |d, cx| {
        d.set_draft("a", Draft::text("AMBRE"), cx);
        let list = SavedDrafts::read(&scope, cx).unwrap();
        d.change_saved_drafts(&list, d.draft_stamp("a"), DraftAction::Save, cx).unwrap();
    });
    let (window, _) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("composer-saved", cx);
        w.render_frame(cx);
        w.click("saved-draft-restore-0", cx);
        w.render_frame(cx);
        assert!(w.try_find("saved-draft-detail").is_none());
        assert_eq!(drafts.read(cx).draft("a").text, "AMBRE");
        assert!(SavedDrafts::read(&scope, cx).unwrap().entries.is_empty());
    }).unwrap();
}

#[gpui_kit::test]
async fn dev_ins_223_mirabelle_apercu_des_remarques_sans_code_ni_choix_implicite(cx: &mut TestAppContext) {
    let (drafts, scope) = setup(cx).await;
    drafts.update(cx, |d, cx| {
        for end in ["AMBRE", "VIOLET"] {
            d.set_draft("a", Draft::text("MIRABELLE"), cx);
            let note = format!("TOKEN=secret123456 {} {end}", "l".repeat(82));
            d.add_note(&scope, d.excerpts_version("a"), &diff(), FILE, (0,0), &note, cx).unwrap();
            let list = SavedDrafts::read(&scope, cx).unwrap();
            d.change_saved_drafts(&list, d.draft_stamp("a"), DraftAction::Save, cx).unwrap();
        }
        d.reset(cx);
        d.load(cx);
    });
    let (window, _) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("composer-saved", cx);
        w.render_frame(cx);
    }).unwrap();
    cx.run_until_parked();
    for (i, end) in ["VIOLET","AMBRE"].into_iter().enumerate() {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let button = w.find(SharedString::from(format!("saved-draft-preview-{i}")));
            let title = button.label().unwrap();
            assert!(title.contains("MIRABELLE") && title.contains(end), "{title}");
            assert!(!title.contains("secret123456") && !title.contains("fraise =") && !title.contains(FILE));
            w.click(SharedString::from(format!("saved-draft-preview-{i}")), cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            with_language(Language::French, || {
                w.render_frame(cx);
                let detail = w.find("saved-draft-detail");
                let text = detail.label().unwrap();
                assert!(text.contains("MIRABELLE") && text.contains("Remarque") && text.contains(end), "{text}");
                assert!(!text.contains("secret123456") && !text.contains("fraise =") && !text.contains(FILE));
                w.click("saved-draft-cancel", cx);
            });
        }).unwrap();
    }
    cx.update(|cx| {
        assert_eq!(SavedDrafts::read(&scope, cx).unwrap().entries.len(), 2);
        assert!(!drafts.read(cx).has_draft("a"));
        assert!(AgentsStore::global(cx).read(cx).queues.is_empty());
    });
}

#[gpui_kit::test]
async fn dev_ins_88_actions_distinctes_sur_trois_notes_du_meme_fichier(cx: &mut TestAppContext) {
    let (drafts, scope) = setup(cx).await;
    drafts.update(cx, |d, cx| {
        for (i, title) in ["UN", "DEUX", "TROIS"].into_iter().enumerate() {
            d.add_note(&scope, i as u64, &diff(), FILE, (i,i), title, cx).unwrap();
        }
    });
    let (window, _) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        for language in [Language::French, Language::English] {
            with_language(language, || {
                w.render_frame(cx);
                for (action, indices) in [("note-remove", 0..3), ("note-edit", 0..3), ("note-up", 1..3), ("note-down", 0..2)] {
                    let mut labels = std::collections::HashSet::new();
                    for i in indices {
                        let button = w.find((action, i as usize));
                        let title = button.label().unwrap();
                        assert!(title.contains(FILE) && labels.insert(title.to_owned()), "{title}");
                    }
                }
            });
        }
    }).unwrap();
}

#[gpui_kit::test]
async fn dev_ins_88_renommage_avec_ou_sans_ancien_chemin_annonce(cx: &mut TestAppContext) {
    let (drafts, scope) = setup(cx).await;
    let mut changes = diff();
    changes.files[0].status = inser_agents::harness::FileStatus::R;
    let mut renamed = changes.files[0].clone();
    renamed.path = "tarifs été.py".into();
    renamed.old_path = Some("tarifs hiver.py".into());
    changes.files.push(renamed);
    cx.update(|cx| AgentsStore::global(cx).update(cx, |s, _| {
        s.changes.insert("a".into(), ChangesSlot::Ready { data:changes.clone() });
    }));
    drafts.update(cx, |d, cx| {
        d.add_note(&scope, 0, &changes, FILE, (0,0), "Prix", cx).unwrap();
        d.add_note(&scope, 1, &changes, "tarifs été.py", (1,1), "Marge", cx).unwrap();
    });
    let (window, _) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        for (language, missing) in [(Language::French,"ancien chemin inconnu"),(Language::English,"previous path unknown")] {
            with_language(language, || {
                w.render_frame(cx);
                for (i, title) in [format!("{missing} → {FILE}"), "tarifs hiver.py → tarifs été.py".into()].iter().enumerate() {
                    let name = w.find(("note-path",i));
                    assert_eq!(name.label(), Some(title.as_str()));
                    assert!(name.visible());
                    assert!(w.find(("note-edit",i)).label().unwrap().contains(title));
                    assert!(w.find(("note-remove",i)).label().unwrap().contains(title));
                }
            });
        }
    }).unwrap();
}

#[gpui_kit::test]
async fn dev_ins_88_un_ancien_focus_sur_un_autre_lien_revient_au_champ(cx: &mut TestAppContext) {
    let (drafts, scope) = setup(cx).await;
    let id = drafts.update(cx, |d, cx| d.add_note(&scope, 0, &diff(), FILE, (1,1), "VIOLET", cx).unwrap().0);
    let (window, view) = cx.update(open);
    let composer = view.read_with(cx, |t,_| t.composer().clone());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let from = view.focus_handle(cx);
        assert!(from.is_rendered(w));
        ExcerptInbox::global(cx).update(cx, |b,cx| b.remember_note("a", id, &from, cx));
        AgentsStore::global(cx).update(cx, |s,cx| { s.epoch += 1; cx.notify(); });
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.focus(&composer.focus_handle(cx), cx);
        w.press("shift-tab", cx);
        assert_eq!(w.find(("note-remove",0usize)).focused(), Some(true));
        w.press("space", cx);
        w.render_frame(cx);
        assert!(composer.focus_handle(cx).is_focused(w));
        assert!(!drafts.read(cx).has_draft("a"));
        assert!(AgentsStore::global(cx).read(cx).queues.is_empty());
    }).unwrap();
}

#[gpui_kit::test]
async fn dev_ins_88_tab_inverse_atteint_chaque_note_et_ses_actions_dans_une_fenetre_basse(cx: &mut TestAppContext) {
    let (drafts, scope) = setup(cx).await;
    drafts.update(cx, |d, cx| {
        for (i, title) in ["UN", "DEUX", "TROIS"].into_iter().enumerate() {
            d.add_note(&scope, i as u64, &diff(), FILE, (i,i), &format!("{title}\n{}", "paragraphe\n".repeat(5)), cx).unwrap();
        }
    });
    let (window, view) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.focus(&view.read(cx).composer().focus_handle(cx), cx);
        for i in (0usize..3).rev() {
            for action in ["note-remove", "note-edit", "note-down", "note-up"] {
                if w.try_find((action, i)).is_none() { continue }
                w.press("shift-tab", cx);
                w.render_frame(cx);
                let button = w.find((action, i));
                assert_eq!(button.focused(), Some(true), "{action} {i}");
                let dock = w.find("thread-dock").bounds();
                let pos = button.bounds();
                assert!(button.visible() && pos.top() >= dock.top() && pos.bottom() <= dock.bottom(),
                    "{action} {i} {pos:?} hors de {dock:?}, formulaire {:?}", w.find("composer-a").bounds());
            }
            w.press("shift-tab", cx);
            w.render_frame(cx);
            let note = w.find(SharedString::from(format!("note-n{}", i+1)));
            assert_eq!(note.focused(), Some(true));
            assert!(note.visible());
        }
        w.press("tab", cx);
        assert_eq!(w.find(("note-down", 0usize)).focused(), Some(true));
        w.press("space", cx);
        w.render_frame(cx);
        assert_eq!(w.find("note-n1").focused(), Some(true));
        let order = |cx: &App| drafts.read(cx).excerpt_set("a").unwrap().notes().map(|n| n.id.clone()).collect::<Vec<_>>();
        assert_eq!(order(cx), ["n2","n1","n3"]);
        w.press("tab", cx);
        assert_eq!(w.find(("note-up", 1usize)).focused(), Some(true));
        w.press("enter", cx);
        w.render_frame(cx);
        assert_eq!(w.find("note-n1").focused(), Some(true));
        assert_eq!(order(cx), ["n1","n2","n3"]);
        assert!(AgentsStore::global(cx).read(cx).queues.is_empty());
    }).unwrap();
}

struct Review {
    thread: Entity<ThreadView>,
    diff: Entity<crate::review::DiffList>,
}

impl Render for Review {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().flex().size_full()
            .child(div().min_w_0().flex_1().h_full().child(self.thread.clone()))
            .child(div().min_w_0().flex_1().h_full().child(self.diff.clone()))
    }
}

#[gpui_kit::test]
async fn dev_ins_88_modification_au_clavier_et_retrait_rendent_le_focus_au_diff_d_origine(cx: &mut TestAppContext) {
    let (drafts, _) = setup(cx).await;
    let (window, pair) = cx.update(|cx| {
        gpui_kit::open_window(Default::default(), cx, |w,cx| cx.new(|cx| {
            let thread = cx.new(|cx| ThreadView::new("a", w, cx));
            let diff = cx.new(|cx| crate::review::DiffList::new("a", w, cx));
            diff.update(cx, |d, cx| d.show_file(FILE, cx));
            Review { thread, diff }
        })).unwrap()
    });
    let thread = pair.read_with(cx, |p,_| p.thread.clone());
    let composer = thread.read_with(cx, |t,_| t.composer().clone());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.render_frame(cx);
        w.click("diff-comment:tarifs printemps.py:R2", cx);
        w.render_frame(cx);
        w.input("PRUNE", cx);
        w.render_frame(cx);
        w.click("diff-note-add", cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(composer.focus_handle(cx).is_focused(w));
        w.press("shift-tab", cx);
        w.press("shift-tab", cx);
        assert_eq!(w.find(("note-edit",0usize)).focused(), Some(true));
        w.press("enter", cx);
        w.render_frame(cx);
        w.press(if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" }, cx);
        w.input("VIOLET", cx);
        w.press("tab", cx);
        assert_eq!(w.find(("note-edit-cancel",0usize)).focused(), Some(true));
        w.press("tab", cx);
        assert_eq!(w.find(("note-edit-save",0usize)).focused(), Some(true));
        w.press("space", cx);
        w.render_frame(cx);
        assert_eq!(w.find(("note-comment",0usize)).label(), Some("VIOLET"));
        assert_eq!(w.find("note-n1").focused(), Some(true));
        w.press("tab", cx);
        w.press("tab", cx);
        assert_eq!(w.find(("note-remove",0usize)).focused(), Some(true));
        w.press("enter", cx);
        w.render_frame(cx);
        assert!(!thread.focus_handle(cx).contains_focused(w, cx));
        assert!(w.focused(cx).is_some_and(|f| f.is_rendered(w)), "le diff conserve le clavier");
        assert!(!drafts.read(cx).has_draft("a"));
        assert!(AgentsStore::global(cx).read(cx).queues.is_empty());
    }).unwrap();
}
