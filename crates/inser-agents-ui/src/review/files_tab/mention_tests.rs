//! DEV-INS-159. Un dossier de session et deux fils en mémoire, sans fichier local ni modèle.
use std::sync::Arc;

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, App, TestAppContext};
use inser_agents::compose::drafts::{Draft, DraftsStore};
use inser_agents::compose::excerpts::{EXCERPT_MAX_BYTES, ExcerptRefusal, Origin, Saved, digest};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::review::tabs::{ReviewTab, ReviewTabs};
use inser_agents::store::HarnessLink;
use serde_json::json;

use super::*;
use crate::thread::composer::Composer;
use crate::thread::excerpt_inbox::ExcerptInbox;

pub(super) fn setup(cx: &mut TestAppContext) -> MockHarness {
    let mock = MockHarness::new(MockOptions::instant());
    mock.set_override("harness_list_dir", Some(Arc::new(|params, _| Box::pin(async move {
        assert_eq!(params["taskId"], "a");
        let entries = match params["path"].as_str().unwrap_or("") {
            "" => json!([
                {"name":"src","path":"src","kind":"dir","ignored":false},
                {"name":"lien","path":"lien","kind":"symlink","ignored":false},
                {"name":"ignoré","path":"ignoré","kind":"dir","ignored":true},
                {"name":"remise-ignorée","path":"remise-ignorée","kind":"file","ignored":true}
            ]),
            "src" => json!([{"name":"remise.py","path":"src/remise.py","kind":"file","ignored":false}]),
            _ => panic!("lecture hors du dossier de la tâche"),
        };
        Ok(json!({"path":params["path"], "entries":entries, "truncated":false}))
    }))));
    mock.set_override("harness_read_file", Some(Arc::new(|params, _| Box::pin(async move {
        assert_eq!(params, json!({"taskId":"a","path":"src/remise.py"}));
        Ok(json!({"path":"src/remise.py","content":"ligne 1\nTOKEN=exemple\n","binary":false,"truncated":false}))
    }))));
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            for id in ["a", "b"] {
                s.tasks.insert(id.into(), serde_json::from_value(json!({
                    "taskId":id, "repo":"/exemple", "engine":"codex", "state":"idle"
                })).unwrap());
                s.logs.entry(id.into()).or_default().loaded = true;
            }
            s.models.insert("codex".into(), vec![]);
            s.link = HarnessLink::Ready;
            s.connected = true;
            s.panes = vec!["a".into()];
            s
        });
        AgentsStore::set_global(cx, store);
        DraftsStore::global(cx).update(cx, |d, cx| d.load(cx));
        ReviewTabs::global(cx).update(cx, |t, cx| t.show("a", ReviewTab::Files, cx));
    });
    mock
}

pub(super) fn files(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<FilesTab>) {
    let pair = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| FilesTab::new("a", w, cx))).unwrap());
    cx.run_until_parked();
    cx.update_window(pair.0, |_, w, cx| {
        w.render_frame(cx);
        w.click(("file-row", 0usize), cx);
    }).unwrap();
    cx.run_until_parked();
    pair
}

fn draft(cx: &mut App, task: &str) -> String {
    DraftsStore::global(cx).read(cx).draft(task).text
}

fn bash(cx: &mut TestAppContext, advertised: bool) {
    use inser_agents::harness::core::{HarnessKind, Launched};
    cx.update(|cx| AgentsStore::global(cx).update(cx, |s, _| {
        s.bash = true;
        s.rpc_protocol = Some(4);
        s.harness_methods = None;
        s.harness_launch = Some(Launched { kind: HarnessKind::Bash, version: None, bash: true, notice: None });
        s.session_protocols.task_files_protocol = advertised.then_some(1);
    }));
}

pub(super) fn preview(cx: &mut TestAppContext) -> AnyWindowHandle {
    let (window, _) = files(cx);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(("file-row", 1usize), cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("code-lines", cx);
        w.press("ctrl-a", cx);
        w.render_frame(cx);
    }).unwrap();
    window
}

#[gpui_kit::test]
fn mention_fichier_au_clavier_sans_lecture_ni_envoi(cx: &mut TestAppContext) {
    let mock = setup(cx);
    let (window, composer) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| Composer::new("a", w, cx))).unwrap());
    cx.update_window(window, |_, w, cx| {
        composer.update(cx, |c, cx| c.focus(w, cx));
        w.render_frame(cx);
        w.input("Décris @remise", cx);
        w.render_frame(cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find_by_label("remise.py").is_some(), "un résultat fichier pour @remise");
        assert!(w.try_find_by_label("remise-ignorée").is_none());
        w.press("enter", cx);
        assert_eq!(draft(cx, "a"), "Décris [remise.py](src/remise.py) ");
        assert!(draft(cx, "b").is_empty());
    }).unwrap();
    assert_eq!(mock.calls_to("harness_list_dir"), [
        json!({"taskId":"a","path":"","forIndex":true}), json!({"taskId":"a","path":"src","forIndex":true}),
    ]);
    assert!(mock.calls_to("harness_read_file").is_empty());
    assert!(mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn dev_ins_171_copier_le_chemin_relatif_brut_ne_copie_pas_la_mention(cx: &mut TestAppContext) {
    let mock = setup(cx);
    let (window, _) = files(cx);
    cx.update_window(window, |_, w, cx| {
        for (index, path) in [(0usize, "src"), (1, "src/remise.py")] {
            w.render_frame(cx);
            w.right_click(("file-row", index), cx);
            w.render_frame(cx);
            assert!(w.try_find("file-mention-copy-path").is_some(), "copier le chemin relatif");
            w.click("file-mention-copy-path", cx);
            assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some(path));
        }
        assert!(draft(cx, "a").is_empty());
    }).unwrap();
    cx.update(|cx| TaskFiles::global(cx).update(cx, |f, cx| {
        let Some(Listing::Ready { dir }) = f.tasks.get_mut("a").unwrap().listings.get_mut("src") else { panic!() };
        dir.entries[0].name = "écran #3%.py".into();
        dir.entries[0].path = "src/écran #3%.py".into();
        cx.notify();
    }));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.right_click(("file-row", 1usize), cx);
        w.press("down", cx);
        w.press("down", cx);
        w.press("enter", cx);
        assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("src/écran #3%.py"));
        assert!(draft(cx, "a").is_empty());
    }).unwrap();
    assert!(mock.calls_to("harness_read_file").is_empty());
    assert!(mock.calls_to("harness_send").is_empty());
}

struct DropScene {
    files: Entity<FilesTab>,
    composer: Entity<Composer>,
}

impl Render for DropScene {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex()
            .child(div().w(px(250.)).flex_none().h_full().child(self.files.clone()))
            .child(div().min_w_0().flex_1().child(self.composer.clone()))
    }
}

fn drop_scene(cx: &mut TestAppContext, task: &'static str) -> AnyWindowHandle {
    let (window, scene) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| {
        let files = cx.new(|cx| FilesTab::new("a", w, cx));
        let composer = cx.new(|cx| Composer::new(task, w, cx));
        cx.new(|_| DropScene { files, composer })
    }).unwrap());
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(("file-row", 0usize), cx);
        scene.read(cx).composer.clone().update(cx, |c, cx| c.focus(w, cx));
        w.render_frame(cx);
        w.input("Décris ça", cx);
        w.press("left", cx);
        w.press("left", cx);
    }).unwrap();
    cx.run_until_parked();
    window
}

#[gpui_kit::test]
fn dev_ins_171_glisser_fichier_et_dossier_insere_au_curseur_sans_ouvrir(cx: &mut TestAppContext) {
    let mock = setup(cx);
    let window = drop_scene(cx, "a");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(draft(cx, "a"), "Décris ça");
        w.drag_to(("file-row", 1usize), "composer-field", cx);
        assert_eq!(draft(cx, "a"), "Décris [remise.py](src/remise.py) ça");
        w.render_frame(cx);
        w.drag_to(("file-row", 0usize), "composer-field", cx);
        assert_eq!(draft(cx, "a"), "Décris [remise.py](src/remise.py) [src](./src) ça");
        w.render_frame(cx);
        assert!(w.try_find_by_label("remise.py").is_some(), "le dossier reste ouvert");
        assert!(draft(cx, "b").is_empty());
    }).unwrap();
    assert!(mock.calls_to("harness_read_file").is_empty());
    assert!(mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn dev_ins_171_bash_garde_la_selection_et_annule_en_une_fois(cx: &mut TestAppContext) {
    let mock = setup(cx);
    bash(cx, true);
    let window = drop_scene(cx, "a");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.press(&inser_ui::keys::keystrokes_for("ctrl-a", cfg!(target_os = "macos")), cx);
        w.drag_to(("file-row", 1usize), "composer-field", cx);
        assert_eq!(draft(cx, "a"), "Décris ça [remise.py](src/remise.py) ");
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.press(&inser_ui::keys::keystrokes_for("ctrl-z", cfg!(target_os = "macos")), cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(draft(cx, "a"), "Décris ça"));
    assert!(mock.calls_to("harness_read_file").is_empty());
    assert!(mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn dev_ins_171_les_depots_externes_restent_des_pieces(cx: &mut TestAppContext) {
    use gpui_kit::{ExternalPaths, FileDropEvent, InputEvent as _};
    let mock = setup(cx);
    let window = drop_scene(cx, "a");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("exemple.txt");
    std::fs::write(&path, "exemple").unwrap();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let paths = ExternalPaths([path].into_iter().collect());
        // GPUI distingue le dernier geste clavier (flèches de drop_scene) d'un mouvement
        // du pointeur. Le fichier du bureau est apporté à la souris.
        w.hover("composer-field", cx);
        let position = w.find("composer-field").bounds().center();
        w.dispatch_event(FileDropEvent::Entered { position, paths }.to_platform_input(), cx);
        w.render_frame(cx);
        assert!(cx.has_active_drag(), "dépôt externe entré");
        w.dispatch_event(FileDropEvent::Pending { position }.to_platform_input(), cx);
        w.render_frame(cx);
        w.dispatch_event(FileDropEvent::Submit { position }.to_platform_input(), cx);
        assert!(DraftsStore::global(cx).read(cx).reading_attachments("a"), "lecture lancée au dépôt");
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        let store = DraftsStore::global(cx);
        let before = store.read(cx).draft("a");
        assert_eq!(before.text, "Décris ça");
        assert_eq!(before.files.len(), 1);
        assert_eq!(before.files[0].name, "exemple.txt");
        w.drag_to(("file-row", 1usize), "composer-field", cx);
        let after = store.read(cx).draft("a");
        assert_eq!(after.files, before.files);
        assert!(after.text.contains("[remise.py](src/remise.py)"));
    }).unwrap();
    assert!(mock.calls_to("harness_read_file").is_empty());
    assert!(mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn dev_ins_171_autre_fil_lien_et_relachement_hors_cible_sans_effet(cx: &mut TestAppContext) {
    let mock = setup(cx);
    let window = drop_scene(cx, "b");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.drag_to(("file-row", 1usize), ("file-row", 0usize), cx);
        assert!(!cx.has_active_drag());
        assert!(w.try_find_by_label("remise.py").is_some());
        w.drag_to(("file-row", 1usize), "composer-field", cx);
        w.drag_to(("file-row", 2usize), "composer-field", cx);
        assert!(draft(cx, "a").is_empty());
        assert_eq!(draft(cx, "b"), "Décris ça");
    }).unwrap();
    assert!(mock.calls_to("harness_read_file").is_empty());
    assert!(mock.calls_to("harness_send").is_empty());
}

fn drag_before_release(w: &mut Window, cx: &mut App, change: impl FnOnce(&mut App)) {
    use gpui_kit::{InputEvent as _, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent};
    w.render_frame(cx);
    let from = w.find(("file-row", 1usize)).bounds().center();
    let to = w.find("composer-field").bounds().center();
    let button = MouseButton::Left;
    let modifiers = Default::default();
    w.dispatch_event(MouseMoveEvent { position: from, pressed_button: None, modifiers }.to_platform_input(), cx);
    w.render_frame(cx);
    w.dispatch_event(MouseDownEvent { button, position: from, modifiers, click_count: 1, first_mouse: false }.to_platform_input(), cx);
    w.render_frame(cx);
    w.dispatch_event(MouseMoveEvent { position: to, pressed_button: Some(button), modifiers }.to_platform_input(), cx);
    w.render_frame(cx);
    assert!(cx.has_active_drag());
    assert!(w.try_find("file-mention-ghost").is_some());
    change(cx);
    w.dispatch_event(MouseUpEvent { button, position: to, modifiers, click_count: 1 }.to_platform_input(), cx);
    assert!(!cx.has_active_drag());
}

#[gpui_kit::test]
fn dev_ins_171_ni_apercu_ni_depot_dans_une_autre_fenetre(cx: &mut TestAppContext) {
    use gpui_kit::{InputEvent as _, MouseButton, MouseMoveEvent, MouseUpEvent};
    let mock = setup(cx);
    let window = drop_scene(cx, "a");
    let (other, _) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| {
        cx.new(|cx| Composer::new("a", w, cx))
    }).unwrap());
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        drag_before_release(w, cx, |cx| {
            cx.update_window(other, |_, w, cx| {
                w.render_frame(cx);
                assert!(w.try_find("file-mention-ghost").is_none());
                let position = w.find("composer-field").bounds().center();
                let button = MouseButton::Left;
                let modifiers = Default::default();
                w.dispatch_event(MouseMoveEvent { position, pressed_button: Some(button), modifiers }.to_platform_input(), cx);
                w.render_frame(cx);
                w.dispatch_event(MouseUpEvent { button, position, modifiers, click_count: 1 }.to_platform_input(), cx);
            }).unwrap();
        });
        assert_eq!(draft(cx, "a"), "Décris ça");
    }).unwrap();
    assert!(mock.calls_to("harness_read_file").is_empty());
    assert!(mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn dev_ins_171_reverifie_source_hote_et_revision_au_relachement(cx: &mut TestAppContext) {
    let mock = setup(cx);
    let window = drop_scene(cx, "a");
    cx.update_window(window, |_, w, cx| {
        let files = TaskFiles::global(cx);
        let state = files.read(cx).files_of("a").clone();
        let store = AgentsStore::global(cx);
        let drafts = DraftsStore::global(cx);
        let client = inser_agents::harness::current_harness_client(cx);
        for change in ["révision", "hôte", "profil", "dossier", "fil", "entrée", "ancêtre", "repli", "onglet", "époque"] {
            drag_before_release(w, cx, |cx| match change {
                "révision" => drafts.update(cx, |d, cx| {
                    d.set_draft("a", Draft::text("autre texte"), cx);
                    d.set_draft("a", Draft::text("Décris ça"), cx);
                }),
                "hôte" => set_harness_client(cx, Some(HarnessClient::new(mock.clone()))),
                "profil" => store.update(cx, |s, _| s.rpc_protocol = Some(1)),
                "dossier" => store.update(cx, |s, _| s.tasks.get_mut("a").unwrap().repo = "/autre".into()),
                "fil" => store.update(cx, |s, _| s.panes = vec!["b".into()]),
                "entrée" | "ancêtre" => files.update(cx, |f, _| {
                    let parent = if change == "entrée" { "src" } else { "" };
                    let Some(Listing::Ready { dir }) = f.tasks.get_mut("a").unwrap().listings.get_mut(parent) else { panic!() };
                    dir.entries[0].kind = DirEntryKind::Symlink;
                }),
                "repli" => files.update(cx, |f, cx| f.toggle_dir("a", "src", cx)),
                "onglet" => ReviewTabs::global(cx).update(cx, |tabs, cx| tabs.show("a", ReviewTab::Changes, cx)),
                _ => store.update(cx, |s, _| s.epoch += 1),
            });
            assert_eq!(draft(cx, "a"), "Décris ça", "{change}");
            assert!(draft(cx, "b").is_empty());
            set_harness_client(cx, client.clone());
            ReviewTabs::global(cx).update(cx, |tabs, cx| tabs.show("a", ReviewTab::Files, cx));
            files.update(cx, |f, _| { f.tasks.insert("a".into(), state.clone()); });
            store.update(cx, |s, _| {
                s.panes = vec!["a".into()];
                s.rpc_protocol = None;
                s.tasks.get_mut("a").unwrap().repo = "/exemple".into();
            });
        }
    }).unwrap();
    assert!(mock.calls_to("harness_read_file").is_empty());
    assert!(mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn menu_fichier_et_dossier_conserve_le_brouillon(cx: &mut TestAppContext) {
    let mock = setup(cx);
    let (window, _) = files(cx);
    cx.update_window(window, |_, w, cx| {
        DraftsStore::global(cx).update(cx, |d, cx| d.set_draft("a", Draft::text("Voir"), cx));
        w.render_frame(cx);
        w.right_click(("file-row", 0usize), cx);
        w.render_frame(cx);
        assert!(w.try_find("file-mention-copy").is_some(), "copier la mention du dossier");
        w.click("file-mention-copy", cx);
        assert_eq!(cx.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some("[src](./src)"));
        assert_eq!(draft(cx, "a"), "Voir");
        w.right_click(("file-row", 1usize), cx);
        w.render_frame(cx);
        w.click("file-mention-add", cx);
        assert_eq!(draft(cx, "a"), "Voir [remise.py](src/remise.py) ");
        assert!(draft(cx, "b").is_empty());
        w.right_click(("file-row", 2usize), cx);
        assert!(w.try_find("file-mention-add").is_none(), "pas de lien symbolique");
    }).unwrap();
    assert!(mock.calls_to("harness_list_dir").iter().all(|p| p.get("forIndex").is_none()));
    assert!(mock.calls_to("harness_read_file").is_empty());
    assert!(mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn mention_dossier_par_tab_et_une_seule_marche_par_requete(cx: &mut TestAppContext) {
    let mock = setup(cx);
    let (window, composer) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| Composer::new("a", w, cx))).unwrap());
    cx.update_window(window, |_, w, cx| {
        composer.update(cx, |c, cx| c.focus(w, cx));
        w.render_frame(cx);
        w.input("Lis @s", cx);
        w.render_frame(cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.input("rc", cx);
        w.render_frame(cx);
        assert!(w.try_find_by_label("src").is_some());
        w.press("tab", cx);
        assert_eq!(draft(cx, "a"), "Lis [src](./src) ");
    }).unwrap();
    assert_eq!(mock.calls_to("harness_list_dir").len(), 2);
    assert!(mock.calls_to("harness_read_file").is_empty());
    assert!(mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn une_entree_sous_le_mauvais_profil_ne_part_pas(cx: &mut TestAppContext) {
    let mock = setup(cx);
    let (window, composer) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| Composer::new("a", w, cx))).unwrap());
    cx.update_window(window, |_, w, cx| {
        composer.update(cx, |c, cx| c.focus(w, cx));
        w.render_frame(cx);
        w.input("@remise", cx);
        w.render_frame(cx);
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find_by_label("remise.py").is_some());
        AgentsStore::global(cx).update(cx, |s, _| s.rpc_protocol = Some(1));
        w.press("enter", cx);
        assert_eq!(draft(cx, "a"), "@remise");
        assert!(draft(cx, "b").is_empty());
    }).unwrap();
    assert!(mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn les_actions_de_l_arbre_reverifient_destination_et_brouillon(cx: &mut TestAppContext) {
    let mock = setup(cx);
    let (window, _) = files(cx);
    cx.update_window(window, |_, w, cx| {
        let store = AgentsStore::global(cx);
        let drafts = DraftsStore::global(cx);
        drafts.update(cx, |d, cx| d.set_draft("a", Draft::text("avant"), cx));
        for change in ["brouillon", "autre fil", "profil", "lien"] {
            w.render_frame(cx);
            w.right_click(("file-row", 1usize), cx);
            w.render_frame(cx);
            match change {
                "brouillon" => drafts.update(cx, |d, cx| d.set_draft("a", Draft::text("texte récent"), cx)),
                "autre fil" => store.update(cx, |s, _| s.panes = vec!["b".into()]),
                "profil" => store.update(cx, |s, _| s.rpc_protocol = Some(1)),
                _ => store.update(cx, |s, _| s.epoch += 1),
            }
            w.click("file-mention-add", cx);
            assert_eq!(draft(cx, "a"), "texte récent", "{change}");
            assert!(draft(cx, "b").is_empty());
            store.update(cx, |s, _| { s.panes = vec!["a".into()]; s.rpc_protocol = None; });
        }
    }).unwrap();
    assert!(mock.calls_to("harness_read_file").is_empty());
    assert!(mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn citation_de_l_apercu_au_clavier_masquee_avant_confirmation(cx: &mut TestAppContext) {
    let mock = setup(cx);
    let window = preview(cx);
    cx.update_window(window, |_, w, cx| {
        w.press(&inser_ui::keys::keystrokes_for("ctrl-shift-i", cfg!(target_os = "macos")), cx);
        let inbox = ExcerptInbox::global(cx);
        let pending = inbox.read(cx).pending_for("a").expect("proposition sur le fil de la session");
        let capture = pending.capture.as_ref().unwrap();
        assert_eq!((capture.first_line, capture.last_line), (1, 2));
        assert_eq!(pending.prepared.as_ref().unwrap().text, "ligne 1\nTOKEN=***");
        assert_eq!(DraftsStore::global(cx).read(cx).excerpts_version("a"), 0);
        inbox.update(cx, |i, cx| i.retarget("b", cx));
        assert!(inbox.read(cx).pending_for("a").is_some());
        assert_eq!(inbox.update(cx, |i, cx| i.confirm(cx)), Ok(Saved::Kept));
        assert_eq!(inbox.update(cx, |i, cx| i.confirm(cx)), Err(ExcerptRefusal::Missing));
        let drafts = DraftsStore::global(cx);
        let set = drafts.read(cx).excerpt_set("a").unwrap();
        let piece = set.excerpts().next().unwrap();
        assert!(matches!(&piece.origin, Origin::File { path, root: None, .. } if path == "src/remise.py"));
        assert_eq!(piece.captured_digest, digest("ligne 1\nTOKEN=***"));
        assert!(!set.to_value().to_string().contains("exemple"));
        assert_eq!(drafts.read(cx).excerpts_version("b"), 0);
        inbox.update(cx, |i, cx| i.check_sources("a", cx));
    }).unwrap();
    cx.run_until_parked();
    assert_eq!(mock.calls_to("harness_read_file").len(), 1);
    assert!(mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn bash_sans_annonce_ne_cherche_pas_et_ne_confond_pas_les_hotes(cx: &mut TestAppContext) {
    let mock = setup(cx);
    bash(cx, false);
    let (window, composer) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| Composer::new("a", w, cx))).unwrap());
    cx.update_window(window, |_, w, cx| {
        composer.update(cx, |c, cx| c.focus(w, cx));
        w.render_frame(cx);
        w.input("@remise", cx);
        w.render_frame(cx);
    }).unwrap();
    cx.run_until_parked();
    assert!(mock.calls_to("harness_list_dir").is_empty());
    bash(cx, true);
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.press("tab", cx);
        assert_eq!(draft(cx, "a"), "[remise.py](src/remise.py) ");
    }).unwrap();
    assert!(mock.calls_to("harness_read_file").is_empty());
}

#[gpui_kit::test]
fn bash_local_citation_au_clic_et_annulation(cx: &mut TestAppContext) {
    let mock = setup(cx);
    bash(cx, true);
    let window = preview(cx);
    cx.update_window(window, |_, w, cx| {
        w.click("file-quote-selection", cx);
        let inbox = ExcerptInbox::global(cx);
        assert_eq!(inbox.read(cx).pending_for("a").unwrap().profile, "bash");
        inbox.update(cx, |i, cx| i.cancel(cx));
        assert!(inbox.read(cx).pending.is_none());
        assert_eq!(DraftsStore::global(cx).read(cx).excerpts_version("a"), 0);
    }).unwrap();
    assert!(mock.calls_to("harness_send").is_empty());
}

#[gpui_kit::test]
fn la_validation_de_l_apercu_refuse_le_nouveau_profil(cx: &mut TestAppContext) {
    let _mock = setup(cx);
    let window = preview(cx);
    cx.update_window(window, |_, w, cx| {
        w.click("file-quote-selection", cx);
        let inbox = ExcerptInbox::global(cx);
        AgentsStore::global(cx).update(cx, |s, _| s.rpc_protocol = Some(1));
        inbox.update(cx, |i, cx| i.review_again(cx));
        assert!(matches!(inbox.update(cx, |i, cx| i.confirm(cx)), Err(ExcerptRefusal::OtherProfile { .. })));
        assert_eq!(DraftsStore::global(cx).read(cx).excerpts_version("a"), 0);
    }).unwrap();
}

#[gpui_kit::test]
fn la_relecture_de_l_apercu_invalide_la_selection(cx: &mut TestAppContext) {
    let _mock = setup(cx);
    let window = preview(cx);
    cx.update_window(window, |_, w, cx| {
        assert!(w.try_find("file-quote-selection").is_some());
        TaskFiles::global(cx).update(cx, |f, cx| f.refresh("a", cx)).detach();
        w.press(&inser_ui::keys::keystrokes_for("ctrl-shift-i", cfg!(target_os = "macos")), cx);
        assert!(ExcerptInbox::global(cx).read(cx).pending.is_none());
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("file-quote-selection").is_none());
    }).unwrap();
}

#[gpui_kit::test]
fn une_selection_trop_grande_est_refusee_sans_decoupe(cx: &mut TestAppContext) {
    let mock = setup(cx);
    mock.set_override("harness_read_file", Some(Arc::new(|_, _| Box::pin(async {
        Ok(json!({"path":"src/remise.py","content":"x".repeat(EXCERPT_MAX_BYTES + 1),"binary":false,"truncated":false}))
    }))));
    let window = preview(cx);
    cx.update_window(window, |_, w, cx| {
        w.click("file-quote-selection", cx);
        let inbox = ExcerptInbox::global(cx);
        assert!(matches!(inbox.update(cx, |i, cx| i.confirm(cx)), Err(ExcerptRefusal::TooLarge { .. })));
        assert_eq!(DraftsStore::global(cx).read(cx).excerpts_version("a"), 0);
    }).unwrap();
}
