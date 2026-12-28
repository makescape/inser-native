//! US34 dans la vraie vue du mode Agents (`AgentsView`, harness simulé) : l'entrée unique du menu
//! Projet de la nouvelle session ouvre le panneau, Échap le referme et rend le champ ; la recette
//! pilotée ajoute ses fichiers synthétiques par le même chemin que la fenêtre du système ; un
//! extrait explicitement choisi devient un brouillon anonyme non envoyé. Tout est écrit dans des
//! dossiers temporaires neufs ; aucun historique réel n'est lu.

use super::recipe::{RECIPE_FOLDER, RECIPE_TRIGGER_VALUE, corpus, install_recipe_in, recipe_files};
use super::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, Entity, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::compose::drafts::{Draft, NEW_DRAFT};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_agents::persist::set_storage;
use inser_core::i18n::{Language, with_language};

pub(super) fn settle(cx: &mut TestAppContext, mock: &MockHarness) {
    for _ in 0..6 {
        cx.run_until_parked();
        mock.settle();
    }
    cx.run_until_parked();
}

pub(super) fn open(cx: &mut TestAppContext, height: f32) -> (AnyWindowHandle, MockHarness, Entity<AgentsStore>) {
    let mock = MockHarness::new(MockOptions::instant());
    let (window, store) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        inser_ui::mode::AppMode::set_agents(cx, true);
        inser_agents_ui::init(cx);
        crate::init(cx);
        let drafts = DraftsStore::global(cx);
        drafts.update(cx, |d, _| {
            d.loaded = true;
            d.save_delay = std::time::Duration::ZERO;
        });
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(1100.0), px(height)) })),
            ..Default::default()
        };
        let (window, view) = gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::AgentsView::new(w, cx))).unwrap();
        (window, view.read(cx).store().clone())
    });
    settle(cx, &mock);
    store.update(cx, |s, cx| {
        s.nav_open = false;
        s.context_open = false;
        s.new_session(None, cx);
    });
    settle(cx, &mock);
    (window, mock, store)
}

pub(super) fn label(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> String {
    let id = id.into();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.find(id).label().unwrap_or_default().to_string()
    })
    .unwrap()
}

pub(super) fn present(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> bool {
    let id = id.into();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(id).is_some()
    })
    .unwrap()
}

pub(super) fn click(cx: &mut TestAppContext, mock: &MockHarness, window: AnyWindowHandle, id: impl Into<ElementId>) {
    let id = id.into();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(id, cx);
    })
    .unwrap();
    settle(cx, mock);
}

/// L'index de l'entrée d'import dans le menu Projet : après les projets et « Choisir un dossier… ».
fn import_entry(cx: &mut TestAppContext, store: &Entity<AgentsStore>) -> usize {
    cx.update(|cx| crate::quick_start::project_options(&store.read(cx).known_repos(cx), None).len() + 1)
}

pub(super) fn open_from_menu(cx: &mut TestAppContext, mock: &MockHarness, window: AnyWindowHandle, store: &Entity<AgentsStore>) {
    let at = import_entry(cx, store);
    click(cx, mock, window, "project-chip");
    click(cx, mock, window, ("project", at));
}

/// Recette : racine temporaire neuve, profil d'Inser dessous, déclencheur posé.
struct RecipeRoot {
    root: tempfile::TempDir,
}

impl RecipeRoot {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("inser-data")).unwrap();
        Self { root }
    }

    fn install(&self, cx: &mut TestAppContext) -> Result<super::recipe::RecipeFiles, String> {
        let (root, data) = (self.root.path().to_path_buf(), self.root.path().join("inser-data"));
        cx.update(|cx| install_recipe_in(cx, Some(&root), Some(&data), Some(RECIPE_TRIGGER_VALUE)))
    }

    fn snapshot(&self) -> Vec<(String, Vec<u8>)> {
        let mut out: Vec<(String, Vec<u8>)> = vec![];
        let folder = self.root.path().join(RECIPE_FOLDER);
        for entry in std::fs::read_dir(&folder).unwrap() {
            let entry = entry.unwrap();
            let bytes = if entry.metadata().unwrap().is_file() { std::fs::read(entry.path()).unwrap() } else { vec![] };
            out.push((entry.file_name().to_string_lossy().to_string(), bytes));
        }
        out.push(("TEMOIN".into(), std::fs::read(folder.join("worktree-existant/TEMOIN.txt")).unwrap()));
        out.sort();
        out
    }
}

/// Une seule entrée discrète dans le menu Projet ; le panneau prend la place du champ, reçoit le
/// focus, Échap le referme et rend le champ (la frappe y revient), le brouillon est intact.
#[gpui_kit::test]
fn us34_entree_du_menu_projet_focus_et_echap(cx: &mut TestAppContext) {
    let (window, mock, store) = open(cx, 900.0);
    assert!(present(cx, window, "quick-start-mode"));
    assert!(!present(cx, window, "quick-start-imports"), "contenu du panneau seulement sur demande");
    let at = import_entry(cx, &store);
    click(cx, &mock, window, "project-chip");
    assert_eq!(label(cx, window, ("project", at)), "Import a Codex or Claude history…");
    assert_eq!(label(cx, window, ("project", at - 1)), "Choose a folder…");
    assert!(!present(cx, window, ("project", at + 1)), "une seule entrée ajoutée");
    click(cx, &mock, window, ("project", at));

    assert!(present(cx, window, "quick-start-imports"));
    assert_eq!(label(cx, window, "quick-start-imports"), "Import a Codex or Claude history");
    assert!(!present(cx, window, "quick-start-mode"), "le panneau remplace le champ");
    assert!(present(cx, window, "import-add-codex") && present(cx, window, "import-add-claude"));
    assert!(!present(cx, window, "import-add-recipe"), "sans recette installée, aucune action de test");
    with_language(Language::French, || {
        assert_eq!(label(cx, window, "quick-start-imports-close"), "Fermer");
        assert_eq!(label(cx, window, "quick-start-imports"), "Importer un historique Codex ou Claude");
    });

    // Échap : le focus était dans le panneau ; il revient au champ.
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.press("escape", cx);
    })
    .unwrap();
    settle(cx, &mock);
    assert!(!present(cx, window, "quick-start-imports"));
    assert!(present(cx, window, "quick-start-mode"));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.input("Après Échap", cx);
    })
    .unwrap();
    settle(cx, &mock);
    cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text, "Après Échap"));

    // « Fermer » fait de même, au clavier comme à la souris.
    open_from_menu(cx, &mock, window, &store);
    click(cx, &mock, window, "quick-start-imports-close");
    assert!(!present(cx, window, "quick-start-imports"));
    cx.update(|cx| assert_eq!(DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text, "Après Échap"));
    assert!(mock.calls_to("harness_start").is_empty());
}

/// Recette pilotée de bout en bout (fenêtre haute : le panneau défile seul et le test ne clique
/// que ce qui est visible) : fichiers synthétiques ajoutés par l'action explicite, projet déplacé,
/// worktree adopté, import, bilan avec le défaut isolé, puis un extrait explicitement choisi
/// devient un brouillon anonyme non envoyé dans un volet libre ; le brouillon existant reste,
/// aucun tour n'est démarré, les fichiers de recette sont inchangés ; un second import reconnaît tout.
#[gpui_kit::test]
fn us34_recette_extrait_vers_un_brouillon_anonyme_non_envoye(cx: &mut TestAppContext) {
    let (window, mock, store) = open(cx, 2400.0);
    let recipe = RecipeRoot::new();
    let files = recipe.install(cx).expect("recette installée sur le harness simulé");
    let originals = recipe.snapshot();
    mock.clear_calls();
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(NEW_DRAFT, Draft::text("Brouillon existant"), cx)));
    settle(cx, &mock);

    open_from_menu(cx, &mock, window, &store);
    click(cx, &mock, window, "import-add-recipe");
    assert_eq!(label(cx, window, ("import-source", 0usize)), "1-codex-recette-a.jsonl");
    assert_eq!(label(cx, window, ("import-source", 3usize)), "3-claude-recette-a.jsonl");
    assert_eq!(label(cx, window, ("import-origin", 0usize)), super::recipe::RECIPE_MOVED_ORIGIN);
    click(cx, &mock, window, ("import-origin-recipe", 0usize));
    click(cx, &mock, window, ("import-origin-keep", 1usize));
    click(cx, &mock, window, "import-adopt-recipe");
    assert_eq!(label(cx, window, "import-confirm"), "Import (3)");
    click(cx, &mock, window, "import-confirm");
    let summary = label(cx, window, "import-summary");
    assert!(summary.starts_with("3 threads imported · 0 already known · 1 failed"), "{summary}");
    assert!(label(cx, window, ("import-report", 2usize)).starts_with("4-codex-corrompu.jsonl · Codex · "));
    assert_eq!(label(cx, window, ("import-report-adopted", 0usize)), format!("{} · worktree adopted", files.worktree.to_string_lossy()));

    let claude = (0..3usize).find(|&k| label(cx, window, ("import-thread", k)).starts_with("Claude")).expect("fil Claude");
    click(cx, &mock, window, ("import-thread", claude));
    // Rien n'est choisi d'office : sans sélection explicite, la copie est inactive.
    click(cx, &mock, window, "import-copy-draft");
    cx.update(|cx| assert!(DraftsStore::global(cx).read(cx).draft(DraftSlot::Second.key()).text.is_empty()));
    let question = ("import-message", 0usize);
    let answer = ("import-message", 1usize);
    assert_eq!(label(cx, window, question), "Message 1 · You: Relis la page de recette.");
    assert_eq!(label(cx, window, answer), "Message 2 · Agent: Page de recette relue.");
    click(cx, &mock, window, answer);
    click(cx, &mock, window, question);
    assert_eq!(label(cx, window, question), "Message 1 · You, chosen: Relis la page de recette.");
    assert_eq!(label(cx, window, answer), "Message 2 · Agent, chosen: Page de recette relue.");
    click(cx, &mock, window, question);
    assert_eq!(label(cx, window, question), "Message 1 · You: Relis la page de recette.");
    assert_eq!(label(cx, window, answer), "Message 2 · Agent, chosen: Page de recette relue.");
    click(cx, &mock, window, "import-recent");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("import-recent-cancel").focused(), Some(true));
        w.press("escape", cx);
    }).unwrap();
    settle(cx, &mock);
    assert!(present(cx, window, "quick-start-imports"));
    assert_eq!(label(cx, window, "import-copy-draft"), "Copy into a new draft (1)");
    assert_eq!(label(cx, window, answer), "Message 2 · Agent, chosen: Page de recette relue.");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("import-recent").focused(), Some(true));
    }).unwrap();
    // Sélection, aperçu, import, bilan, archive et choix d'extrait : aucun appel au harness.
    assert!(mock.calls().is_empty(), "aucun appel au harness avant la copie : {:?}", mock.calls());
    click(cx, &mock, window, "import-copy-draft");

    // Le brouillon d'extrait s'ouvre dans un volet libre, avec le projet déplacé ; le panneau est
    // refermé et rien n'est parti.
    let moved = files.moved_to.to_string_lossy().to_string();
    let (active, project) = store.read_with(cx, |s, _| (s.draft_slot(s.active_pane()), s.draft_project(DraftSlot::Second).cloned()));
    assert_eq!(active, Some(DraftSlot::Second));
    assert_eq!(project.as_deref(), Some(moved.as_str()));
    assert!(!present(cx, window, "quick-start-imports"));
    let root = recipe.root.path().to_string_lossy().to_string();
    cx.update(|cx| {
        let d = DraftsStore::global(cx).read(cx);
        assert_eq!(d.draft(NEW_DRAFT).text, "Brouillon existant", "le brouillon existant reste");
        let text = d.draft(DraftSlot::Second.key()).text;
        assert!(text.contains("> Page de recette relue.") && !text.contains("Relis la page de recette."), "seul le message choisi : {text}");
        for private in ["recette-a", "compte", root.as_str(), "jsonl"] {
            assert!(!text.contains(private), "brouillon anonyme, sans {private} : {text}");
        }
    });
    // Zéro tour démarré : le seul appel depuis l'installation de la recette est la sonde en lecture
    // du dossier que la nouvelle session fait pour tout projet montré (« dossier ou worktree »).
    let calls = mock.calls();
    assert_eq!(calls, vec![("harness_folder_kind".to_string(), serde_json::json!({ "folder": moved }))], "aucun tour ni envoi");
    store.read_with(cx, |s, _| assert!(s.tasks.is_empty(), "aucune session"));

    // Second import : tout est reconnu ; les originaux sont intacts.
    store.update(cx, |s, cx| s.new_session(None, cx));
    settle(cx, &mock);
    mock.clear_calls();
    open_from_menu(cx, &mock, window, &store);
    click(cx, &mock, window, "import-add-recipe");
    click(cx, &mock, window, ("import-origin-recipe", 0usize));
    click(cx, &mock, window, ("import-origin-keep", 1usize));
    click(cx, &mock, window, "import-confirm");
    let summary = label(cx, window, "import-summary");
    assert!(summary.starts_with("0 threads imported · 3 already known · 1 failed"), "{summary}");
    assert!(mock.calls().is_empty(), "second import sans appel au harness : {:?}", mock.calls());
    assert_eq!(recipe.snapshot(), originals, "fichiers de recette inchangés");
    assert!(inser_agents::persist::imports::may_dispose(&cx.update(|cx| inser_agents::persist::storage(cx)), &store.read_with(cx, |s, _| s.draft_profile()), &files.moved_to));
    assert!(!inser_agents::persist::imports::may_dispose(&cx.update(|cx| inser_agents::persist::storage(cx)), &store.read_with(cx, |s, _| s.draft_profile()), &files.worktree.join("sous-dossier")), "worktree adopté hors du cycle de suppression");
}

/// Dans une fenêtre basse, l'en-tête et « Fermer » restent visibles (le contenu défile). Un
/// changement de profil referme le panneau sans rien écrire pour l'autre profil, et le dit dans
/// la langue affichée.
#[gpui_kit::test]
fn us34_changement_de_profil_referme_le_panneau(cx: &mut TestAppContext) {
    let (window, mock, store) = open(cx, 420.0);
    open_from_menu(cx, &mock, window, &store);
    assert!(present(cx, window, "quick-start-imports"));
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("quick-start-imports-close", cx);
    })
    .unwrap();
    settle(cx, &mock);
    assert!(!present(cx, window, "quick-start-imports"), "« Fermer » visible et actif en fenêtre basse");
    open_from_menu(cx, &mock, window, &store);
    store.update(cx, |s, cx| {
        s.rpc_protocol = Some(2);
        cx.notify();
    });
    settle(cx, &mock);
    assert!(!present(cx, window, "quick-start-imports"));
    assert!(label(cx, window, "quick-start-imports-notice").contains("The profile changed"));
    with_language(Language::French, || {
        assert!(label(cx, window, "quick-start-imports-notice").contains("Le profil a changé"));
    });
}

/// La recette est refusée sans déclencheur, hors du harness simulé, sans racine absolue ou avec
/// un profil hors de la racine ; un fichier différent déjà présent n'est jamais remplacé ; une
/// relance identique est acceptée.
#[gpui_kit::test]
fn us34_recette_gardee_par_harness_simule_racine_et_profil(cx: &mut TestAppContext) {
    let (_window, _mock, _store) = open(cx, 600.0);
    let recipe = RecipeRoot::new();
    let (root, data) = (recipe.root.path().to_path_buf(), recipe.root.path().join("inser-data"));
    let outside = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        assert!(install_recipe_in(cx, Some(&root), Some(&data), None).unwrap_err().contains("INSER_IMPORT_RECIPE"));
        assert!(install_recipe_in(cx, Some(std::path::Path::new("relatif")), Some(&data), Some(RECIPE_TRIGGER_VALUE)).is_err());
        assert!(install_recipe_in(cx, Some(&root), Some(outside.path()), Some(RECIPE_TRIGGER_VALUE)).unwrap_err().contains("INSER_DATA_DIR"));
        assert!(install_recipe_in(cx, Some(&root), Some(&root), Some(RECIPE_TRIGGER_VALUE)).is_err(), "le profil doit être sous la racine");
        assert!(install_recipe_in(cx, Some(&root), None, Some(RECIPE_TRIGGER_VALUE)).is_err());
        assert!(recipe_files(cx).is_none());
    });
    assert!(!root.join(RECIPE_FOLDER).exists(), "aucun refus n'écrit");

    // Un fichier différent déjà là : refusé, laissé tel quel.
    std::fs::create_dir(root.join(RECIPE_FOLDER)).unwrap();
    let (_, name, _) = &corpus()[0];
    std::fs::write(root.join(RECIPE_FOLDER).join(name), "autre contenu").unwrap();
    assert!(recipe.install(cx).unwrap_err().contains("left untouched"));
    assert_eq!(std::fs::read_to_string(root.join(RECIPE_FOLDER).join(name)).unwrap(), "autre contenu");
    std::fs::remove_file(root.join(RECIPE_FOLDER).join(name)).unwrap();
    let first = recipe.install(cx).unwrap();
    assert_eq!(recipe.install(cx).unwrap(), first, "relance identique acceptée");
    assert!(first.files.iter().all(|(_, p)| p.starts_with(root.canonicalize().unwrap())));

    // Hors du harness simulé : refusée, et une recette installée n'est plus proposée.
    struct NotMock;
    impl inser_agents::harness::HarnessTransport for NotMock {
        fn call(&self, _: &str, _: serde_json::Value) -> inser_agents::harness::HarnessFuture<serde_json::Value> {
            use futures::FutureExt as _;
            futures::future::ready(Err("hors recette".into())).boxed()
        }
        fn subscribe(&self, _: inser_agents::harness::EventSink) -> inser_agents::harness::HarnessFuture<inser_agents::harness::Subscription> {
            use futures::FutureExt as _;
            futures::future::ready(Err("hors recette".into())).boxed()
        }
    }
    cx.update(|cx| {
        set_harness_client(cx, Some(HarnessClient::new(NotMock)));
        assert!(recipe_files(cx).is_none());
        assert!(install_recipe_in(cx, Some(&root), Some(&data), Some(RECIPE_TRIGGER_VALUE)).unwrap_err().contains("simulated harness"));
    });
}
