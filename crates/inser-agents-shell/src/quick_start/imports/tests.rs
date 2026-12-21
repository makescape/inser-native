//! Panneau d'import (US34) dans une vraie fenêtre GPUI de test, sur des fichiers synthétiques
//! écrits dans des dossiers temporaires neufs ; le stockage est en mémoire ou temporaire. Les
//! fenêtres du système (choix de fichiers) ne sont pas ouvertes : les chemins sont passés comme
//! elles les rendraient.

use super::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, Entity, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::compose::drafts::{Draft, NEW_DRAFT};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_core::i18n::{Language, with_language};
use serde_json::json;
use std::cell::RefCell;
use std::rc::Rc;

fn jsonl(lines: &[serde_json::Value]) -> String {
    lines.iter().map(|l| format!("{l}\n")).collect()
}

fn codex(id: &str, cwd: &str, user: &str, agent: &str) -> String {
    jsonl(&[
        json!({"type": "session_meta", "payload": {"id": id, "cwd": cwd, "timestamp": "2026-12-01T10:00:00Z"}}),
        json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": user}]}}),
        json!({"type": "response_item", "payload": {"type": "function_call", "name": "shell", "arguments": "{}"}}),
        json!({"type": "response_item", "payload": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": agent}]}}),
    ])
}

fn claude(id: &str, cwd: &str, user: &str, agent: &str) -> String {
    jsonl(&[
        json!({"type": "user", "sessionId": id, "cwd": cwd, "message": {"role": "user", "content": user}}),
        json!({"type": "assistant", "sessionId": id, "cwd": cwd, "message": {"role": "assistant", "content": [{"type": "thinking", "thinking": "caché"}, {"type": "text", "text": agent}]}}),
    ])
}

struct Corpus {
    dir: tempfile::TempDir,
}

impl Corpus {
    fn new() -> Self {
        Self { dir: tempfile::tempdir().unwrap() }
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let p = self.dir.path().join(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    fn snapshot(&self) -> Vec<(String, Vec<u8>, std::time::SystemTime)> {
        let mut out: Vec<_> = std::fs::read_dir(self.dir.path())
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                (e.file_name().to_string_lossy().to_string(), std::fs::read(e.path()).unwrap(), e.metadata().unwrap().modified().unwrap())
            })
            .collect();
        out.sort();
        out
    }
}

fn open(cx: &mut TestAppContext, build: impl FnOnce(&mut Context<ImportHistoryPanel>) -> ImportHistoryPanel + 'static) -> (AnyWindowHandle, Entity<ImportHistoryPanel>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_local_store(cx, LocalStore::memory());
        inser_agents_ui::init(cx);
        let drafts = DraftsStore::global(cx);
        drafts.update(cx, |d, _| {
            d.loaded = true;
            d.save_delay = std::time::Duration::ZERO;
        });
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(960.0), px(2400.0)) })),
            ..Default::default()
        };
        let (window, view) = gpui_kit::open_window(options, cx, |_, cx| cx.new(build)).unwrap();
        (window, view)
    })
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    let id = id.into();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn label(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> String {
    let id = id.into();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.find(id).label().unwrap_or_default().to_string()
    })
    .unwrap()
}

/// AC-34.1 à .3 par l'interface, en français : sélection typée, destination explicite exigée,
/// remappage, import, bilan avec le défaut isolé, archive consultable, extrait vers un nouveau
/// brouillon (le brouillon existant reste), second import sans doublon, sources inchangées.
#[gpui_kit::test]
fn import_history_panneau_du_choix_au_brouillon_en_francais(cx: &mut TestAppContext) {
    with_language(Language::French, || {
        let c = Corpus::new();
        let a = c.file("codex-a.jsonl", &codex("fictif-a", "/fictif/ancien/app", "Corrige le filtre.", "Filtre corrigé."));
        let b = c.file("codex-b.jsonl", &codex("fictif-b", "/fictif/garde", "Ajoute un test.", "Test ajouté."));
        let bad = c.file("casse.jsonl", "{pas du json\n");
        let d = c.file("claude.jsonl", &claude("fictif-a", "/fictif/ancien/app", "Relis la page.", "Page relue."));
        let originals = c.snapshot();
        let moved = tempfile::tempdir().unwrap();
        let moved_path = moved.path().to_string_lossy().to_string();
        let data = tempfile::tempdir().unwrap();
        let storage = Storage::dir(data.path());
        let (window, panel) = open(cx, move |cx| ImportHistoryPanel::new(storage, "kernel-test", vec!["compte-fictif".into()], cx));
        let events: Rc<RefCell<Vec<ImportPanelEvent>>> = Rc::default();
        let seen = events.clone();
        cx.update(|cx| cx.subscribe(&panel, move |_, e: &ImportPanelEvent, _| seen.borrow_mut().push(e.clone())).detach());
        cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(NEW_DRAFT, Draft::text("Brouillon existant"), cx)));

        panel.update(cx, |p, cx| {
            p.add_sources(HistoryProvider::Codex, vec![a.clone(), b.clone(), bad.clone()], cx);
            p.add_sources(HistoryProvider::Claude, vec![d.clone()], cx);
        });
        cx.run_until_parked();
        assert_eq!(label(cx, window, ("import-source", 3usize)), "claude.jsonl");
        assert!(label(cx, window, ("import-source-destination", 0usize)).contains("Choisis une destination"));
        assert!(label(cx, window, ("import-source-detail", 0usize)).contains("2 messages"));
        assert!(label(cx, window, ("import-source-detail", 0usize)).contains("1 outils"));
        assert!(label(cx, window, ("import-source-detail", 2usize)).contains("Aucune conversation"));
        assert!(label(cx, window, "import-mode-native").contains("lecture seule"));

        // Sans destination, la confirmation ne fait rien.
        click(cx, window, "import-confirm");
        assert!(panel.read_with(cx, |p, _| p.report().is_none()));

        // Compte choisi, projet déplacé vers un nouveau dossier, l'autre gardé.
        click(cx, window, ("import-source-account", 3usize));
        assert_eq!(label(cx, window, ("import-source-account", 3usize)), "Compte : compte-fictif");
        panel.update(cx, |p, cx| p.set_origin("/fictif/ancien/app", Some(OriginChoice::MoveTo(moved_path.clone())), cx));
        cx.run_until_parked();
        assert_eq!(label(cx, window, ("import-origin", 1usize)), "/fictif/garde");
        click(cx, window, ("import-origin-keep", 1usize));
        assert_eq!(label(cx, window, ("import-origin-choice", 1usize)), "Gardé au même chemin");
        assert!(label(cx, window, ("import-source-destination", 0usize)).contains(&format!("→ {moved_path}")));
        assert_eq!(label(cx, window, "import-confirm"), "Importer (3)");

        click(cx, window, "import-confirm");
        let summary = label(cx, window, "import-summary");
        assert!(summary.contains("3 fils importés") && summary.contains("1 en échec") && summary.contains("Aucune session n’a été démarrée"), "{summary}");
        let failed = label(cx, window, ("import-report", 2usize));
        assert!(failed.starts_with("casse.jsonl · Codex · ") && failed.contains("Aucune conversation"), "{failed}");
        let threads = panel.read_with(cx, |p, _| p.threads().to_vec());
        assert_eq!(threads.len(), 3);
        let claude_thread = threads.iter().position(|t| t.provider == HistoryProvider::Claude).unwrap();
        assert_eq!(threads[claude_thread].destination, moved_path);
        assert_eq!(threads[claude_thread].account.as_deref(), Some("compte-fictif"));

        // Archive en lecture seule, extrait vers un nouveau brouillon.
        click(cx, window, ("import-thread", claude_thread));
        assert!(label(cx, window, "import-native").contains("Reprise native indisponible"));
        assert_eq!(label(cx, window, ("import-message", 1usize)), "Agent : Page relue.");
        click(cx, window, ("import-message", 1usize));
        assert_eq!(label(cx, window, ("import-message", 1usize)), "Agent, choisi : Page relue.");
        assert_eq!(label(cx, window, "import-copy-draft"), "Copier dans un nouveau brouillon (1)");
        click(cx, window, "import-copy-draft");
        assert_eq!(*events.borrow(), vec![ImportPanelEvent::OpenDraft { slot: DraftSlot::Second, project: moved_path.clone() }]);
        cx.update(|cx| {
            let d = DraftsStore::global(cx).read(cx);
            assert_eq!(d.draft(NEW_DRAFT).text, "Brouillon existant");
            let copied = d.draft(DraftSlot::Second.key()).text;
            assert!(copied.contains("> Page relue.") && !copied.contains("> Relis la page."), "seul le message choisi est cité : {copied}");
        });
        assert!(label(cx, window, "import-notice").contains("Rien n’a été envoyé"));

        // Second import : tout est reconnu, aucun doublon.
        click(cx, window, "import-confirm");
        let summary = label(cx, window, "import-summary");
        assert!(summary.contains("0 fils importés · 3 déjà connus · 1 en échec"), "{summary}");
        assert_eq!(panel.read_with(cx, |p, _| p.threads().len()), 3);
        assert_eq!(c.snapshot(), originals, "sources inchangées");
    });
}

/// Arrêt demandé pendant l'import, en anglais : rien d'écrit à moitié, la relance reprend, la
/// suivante reconnaît tout.
#[gpui_kit::test]
fn import_history_panneau_arrete_puis_reprend_en_anglais(cx: &mut TestAppContext) {
    let c = Corpus::new();
    let files = vec![
        c.file("1.jsonl", &codex("s-1", "/fictif/app", "One.", "Done one.")),
        c.file("2.jsonl", &codex("s-2", "/fictif/app", "Two.", "Done two.")),
        c.file("3.jsonl", &codex("s-3", "/fictif/app", "Three.", "Done three.")),
    ];
    let (window, panel) = open(cx, |cx| ImportHistoryPanel::new(Storage::memory(), "kernel-test", vec![], cx));
    panel.update(cx, |p, cx| {
        p.add_sources(HistoryProvider::Codex, files, cx);
        p.set_origin("/fictif/app", Some(OriginChoice::Keep), cx);
    });
    cx.run_until_parked();
    assert_eq!(label(cx, window, ("import-origin-choice", 0usize)), "Kept at the same path");
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("import-confirm", cx);
        w.render_frame(cx);
        assert_eq!(w.find("import-confirm").label().unwrap_or_default().to_string(), "Importing…");
        w.click("import-stop", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let summary = label(cx, window, "import-summary");
    assert!(summary.contains("interrupted, run it again to resume") && summary.contains("No session was started."), "{summary}");
    assert!(panel.read_with(cx, |p, _| p.threads().is_empty() && !p.running()));

    click(cx, window, "import-confirm");
    assert!(label(cx, window, "import-summary").starts_with("3 threads imported · 0 already known · 0 failed"));
    click(cx, window, "import-confirm");
    assert!(label(cx, window, "import-summary").starts_with("0 threads imported · 3 already known"));
    assert_eq!(label(cx, window, ("import-thread", 0usize)).split(" · ").next(), Some("Codex"));
}

/// Après une commande asynchrone : l'import attend l'aperçu de la sélection exacte, une réponse
/// tardive (fenêtre du système) pendant l'import ne change rien et le dit, le plafond de fichiers
/// est annoncé.
#[gpui_kit::test]
fn import_history_panneau_garde_la_selection_apres_l_asynchrone(cx: &mut TestAppContext) {
    let c = Corpus::new();
    let a = c.file("a.jsonl", &codex("s-a", "/fictif/app", "Un.", "Fait un."));
    let b = c.file("b.jsonl", &codex("s-b", "/fictif/app", "Deux.", "Fait deux."));
    let late = c.file("tard.jsonl", &claude("s-c", "/fictif/autre", "Trois.", "Fait trois."));
    let worktree = tempfile::tempdir().unwrap();
    let (window, panel) = open(cx, |cx| ImportHistoryPanel::new(Storage::memory(), "kernel-test", vec![], cx));
    panel.update(cx, |p, cx| {
        p.add_sources(HistoryProvider::Codex, vec![a.clone()], cx);
        p.set_origin("/fictif/app", Some(OriginChoice::Keep), cx);
    });
    cx.run_until_parked();
    assert!(panel.read_with(cx, |p, _| p.can_import()));
    // Sélection changée : tant que son aperçu n'est pas lu, l'import est fermé.
    panel.update(cx, |p, cx| {
        p.add_sources(HistoryProvider::Codex, vec![b.clone()], cx);
        assert!(!p.can_import());
    });
    cx.run_until_parked();
    assert_eq!(label(cx, window, "import-confirm"), "Import (2)");

    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("import-confirm", cx);
    })
    .unwrap();
    panel.update(cx, |p, cx| {
        assert!(p.running());
        p.add_sources(HistoryProvider::Claude, vec![late.clone()], cx);
        p.set_origin("/fictif/autre", Some(OriginChoice::Keep), cx);
        p.adopt_folder(worktree.path().to_path_buf(), cx);
        assert_eq!(p.sources().len(), 2, "sélection inchangée pendant l'import");
        assert!(p.plan().adopt.is_empty() && p.plan().keep == vec!["/fictif/app".to_string()]);
        assert!(p.notice().is_some_and(|n| n.contains("An import is running")));
    });
    cx.run_until_parked();
    assert!(label(cx, window, "import-summary").starts_with("2 threads imported"));

    // Plafond : au-delà, les fichiers ne sont pas ajoutés et le panneau le dit.
    let many: Vec<PathBuf> = (0..MAX_SOURCES + 5).map(|i| PathBuf::from(format!("/fictif/absent-{i}.jsonl"))).collect();
    panel.update(cx, |p, cx| p.add_sources(HistoryProvider::Claude, many, cx));
    cx.run_until_parked();
    let left_out = 7;
    panel.read_with(cx, |p, _| {
        assert_eq!(p.sources().len(), MAX_SOURCES);
        assert_eq!(p.notice(), Some(format!("At most {MAX_SOURCES} files per import: {left_out} not added.")));
    });
    with_language(Language::French, || {
        panel.update(cx, |p, cx| p.add_sources(HistoryProvider::Claude, vec![late.clone()], cx));
        assert!(label(cx, window, "import-notice").contains("1 non ajoutés"));
    });
}

fn present(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> bool {
    let id = id.into();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(id).is_some()
    })
    .unwrap()
}

/// Un panneau prêt : `files` importés (projet `/fictif/app` gardé), sur `storage`.
fn imported(cx: &mut TestAppContext, storage: Storage, files: Vec<PathBuf>) -> (AnyWindowHandle, Entity<ImportHistoryPanel>) {
    let (window, panel) = open(cx, move |cx| ImportHistoryPanel::new(storage, "kernel-test", vec![], cx));
    panel.update(cx, |p, cx| {
        p.add_sources(HistoryProvider::Codex, files, cx);
        p.set_origin("/fictif/app", Some(OriginChoice::Keep), cx);
    });
    cx.run_until_parked();
    click(cx, window, "import-confirm");
    (window, panel)
}

/// Destination occupée : un volet en cours de démarrage n'est jamais pris, un brouillon occupé
/// jamais remplacé ; quand tous le sont, la copie est refusée, rien n'est émis et le panneau le
/// dit dans la langue affichée.
#[gpui_kit::test]
fn import_history_panneau_respecte_les_brouillons_occupes(cx: &mut TestAppContext) {
    let c = Corpus::new();
    let a = c.file("a.jsonl", &codex("s-a", "/fictif/app", "Un.", "Fait un."));
    let (window, panel) = imported(cx, Storage::memory(), vec![a]);
    let events: Rc<RefCell<Vec<ImportPanelEvent>>> = Rc::default();
    let seen = events.clone();
    cx.update(|cx| cx.subscribe(&panel, move |_, e: &ImportPanelEvent, _| seen.borrow_mut().push(e.clone())).detach());
    click(cx, window, ("import-thread", 0usize));

    // Premier brouillon occupé, deuxième volet en démarrage : l'extrait va au troisième.
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(NEW_DRAFT, Draft::text("Occupé"), cx)));
    panel.update(cx, |p, _| p.set_busy_slots(vec![DraftSlot::Second]));
    click(cx, window, ("import-message", 0usize));
    click(cx, window, "import-copy-draft");
    assert_eq!(*events.borrow(), vec![ImportPanelEvent::OpenDraft { slot: DraftSlot::Third, project: "/fictif/app".into() }]);
    let drafts = |cx: &mut TestAppContext| {
        cx.update(|cx| DraftSlot::ALL.map(|slot| DraftsStore::global(cx).read(cx).draft(slot.key()).text))
    };
    let after_copy = drafts(cx);
    assert_eq!(after_copy[0], "Occupé");
    assert!(after_copy[1].is_empty(), "volet en démarrage jamais pris");
    assert!(after_copy[2].contains("> Un.") && !after_copy[2].contains("Fait un."), "{}", after_copy[2]);

    // Tous occupés ou en démarrage : refus explicite, rien n'est remplacé, aucun événement.
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(DraftSlot::Fourth.key(), Draft::text("Quatre"), cx)));
    let before = drafts(cx);
    click(cx, window, ("import-message", 1usize));
    click(cx, window, "import-copy-draft");
    assert_eq!(events.borrow().len(), 1, "aucun nouveau brouillon à ouvrir");
    assert_eq!(drafts(cx), before, "aucun brouillon remplacé");
    assert_eq!(label(cx, window, "import-notice"), "All drafts are in use. Send or clear a draft and try again.");
    with_language(Language::French, || {
        assert_eq!(label(cx, window, "import-notice"), "Tous les brouillons sont occupés. Envoie ou vide un brouillon et réessaie.");
    });
}

/// Import déjà connu entre l'aperçu et la confirmation : deux panneaux du même profil lisent le
/// même lot ; le premier importe, le second confirme ensuite sur un aperçu devenu ancien. Le fil
/// est reconnu sans doublon et l'aperçu relu l'annonce comme déjà importé.
#[gpui_kit::test]
fn import_history_panneau_reconnait_un_import_fait_ailleurs(cx: &mut TestAppContext) {
    let c = Corpus::new();
    let a = c.file("a.jsonl", &codex("s-a", "/fictif/app", "Un.", "Fait un."));
    let storage = Storage::memory();
    let shared = storage.clone();
    let (window, panel) = open(cx, move |cx| ImportHistoryPanel::new(storage, "kernel-test", vec![], cx));
    let other = cx.update(|cx| cx.new(|cx| ImportHistoryPanel::new(shared, "kernel-test", vec![], cx)));
    for p in [&panel, &other] {
        p.update(cx, |p, cx| {
            p.add_sources(HistoryProvider::Codex, vec![a.clone()], cx);
            p.set_origin("/fictif/app", Some(OriginChoice::Keep), cx);
        });
    }
    cx.run_until_parked();
    let state = |p: &Entity<ImportHistoryPanel>, cx: &mut TestAppContext| {
        p.read_with(cx, |p, _| p.preview().and_then(|v| v.entries[0].read.as_ref().ok().map(|t| t.state)))
    };
    assert_eq!(state(&other, cx), Some(KnownState::New));
    click(cx, window, "import-confirm");
    assert!(label(cx, window, "import-summary").starts_with("1 threads imported · 0 already known"));

    // L'aperçu du second panneau est ancien ; sa confirmation reconnaît le fil.
    assert!(other.read_with(cx, |p, _| p.can_import()));
    other.update(cx, |p, cx| p.confirm(cx));
    cx.run_until_parked();
    let summary = other.read_with(cx, |p, _| p.report().map(ImportReport::summary)).unwrap_or_default();
    assert!(summary.starts_with("0 threads imported · 1 already known · 0 failed"), "{summary}");
    assert_eq!(other.read_with(cx, |p, _| p.threads().len()), 1, "aucun doublon");
    assert_eq!(state(&other, cx), Some(KnownState::Imported), "aperçu relu");
}

/// Bornes du panneau : au plus [`MAX_ADOPTED`] worktrees (annoncé), les messages d'un fil par
/// pages de [`PAGE`] avec « Afficher plus » et le nombre masqué, un message long abrégé à l'écran.
#[gpui_kit::test]
fn import_history_panneau_borne_worktrees_et_messages(cx: &mut TestAppContext) {
    let c = Corpus::new();
    let mut lines = vec![json!({"type": "session_meta", "payload": {"id": "s-long", "cwd": "/fictif/app"}})];
    for i in 0..PAGE / 2 + 1 {
        let user = if i == 0 { "x".repeat(MESSAGE_PREVIEW_CHARS + 100) } else { format!("Question {i}.") };
        lines.push(json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": user}]}}));
        lines.push(json!({"type": "response_item", "payload": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": format!("Réponse {i}.")}]}}));
    }
    let long = c.file("long.jsonl", &jsonl(&lines));
    let (window, panel) = imported(cx, Storage::memory(), vec![long]);
    click(cx, window, ("import-thread", 0usize));

    let first = label(cx, window, ("import-message", 0usize));
    assert!(first.ends_with('…') && first.contains(&"x".repeat(MESSAGE_PREVIEW_CHARS)) && !first.contains(&"x".repeat(MESSAGE_PREVIEW_CHARS + 1)), "{first}");
    assert!(present(cx, window, ("import-message", PAGE - 1)));
    assert!(!present(cx, window, ("import-message", PAGE)), "une page à la fois");
    assert_eq!(label(cx, window, "import-more-messages"), "Show 2 more (2 hidden)");
    with_language(Language::French, || {
        assert_eq!(label(cx, window, "import-more-messages"), "Afficher 2 de plus (2 masqués)");
    });
    panel.update(cx, |p, cx| p.show_more_messages(cx));
    assert!(present(cx, window, ("import-message", PAGE + 1)));
    assert!(!present(cx, window, "import-more-messages"));

    let roots = tempfile::tempdir().unwrap();
    panel.update(cx, |p, cx| {
        for i in 0..MAX_ADOPTED + 3 {
            p.adopt_folder(roots.path().join(format!("wt-{i}")), cx);
        }
        assert_eq!(p.plan().adopt.len(), MAX_ADOPTED);
        assert_eq!(p.notice(), Some(format!("At most {MAX_ADOPTED} worktrees per import.")));
    });
    // Le même message se relit dans l'autre langue, sans refaire l'action.
    with_language(Language::French, || {
        assert_eq!(panel.read_with(cx, |p, _| p.notice()), Some(format!("Au plus {MAX_ADOPTED} worktrees par import.")));
    });
}

/// Profil changé après l'ouverture (connexion relue entre-temps) : ni la copie d'extrait ni un
/// nouvel import n'écrivent pour l'ancien profil ; le panneau le dit dans la langue affichée.
#[gpui_kit::test]
fn import_history_panneau_refuse_apres_changement_de_profil(cx: &mut TestAppContext) {
    let c = Corpus::new();
    let a = c.file("a.jsonl", &codex("s-a", "/fictif/app", "Un.", "Fait un."));
    let b = c.file("b.jsonl", &codex("s-b", "/fictif/app", "Deux.", "Fait deux."));
    let storage = Storage::memory();
    let check = storage.clone();
    let (store, profile) = cx.update(|cx| {
        inser_agents::persist::set_storage(cx, Storage::memory());
        let store = AgentsStore::global(cx);
        let profile = store.read(cx).draft_profile();
        (store, profile)
    });
    let opened = profile.clone();
    let (window, panel) = open(cx, move |cx| ImportHistoryPanel::new(storage, opened, vec![], cx));
    let events: Rc<RefCell<Vec<ImportPanelEvent>>> = Rc::default();
    let seen = events.clone();
    cx.update(|cx| cx.subscribe(&panel, move |_, e: &ImportPanelEvent, _| seen.borrow_mut().push(e.clone())).detach());
    panel.update(cx, |p, cx| {
        p.add_sources(HistoryProvider::Codex, vec![a], cx);
        p.set_origin("/fictif/app", Some(OriginChoice::Keep), cx);
    });
    cx.run_until_parked();
    click(cx, window, "import-confirm");
    click(cx, window, ("import-thread", 0usize));
    click(cx, window, ("import-message", 0usize));
    panel.update(cx, |p, cx| p.add_sources(HistoryProvider::Codex, vec![b], cx));
    cx.run_until_parked();
    assert!(panel.read_with(cx, |p, _| p.can_import()));

    // Le profil en service change.
    store.update(cx, |s, cx| {
        s.rpc_protocol = Some(2);
        cx.notify();
    });
    assert_ne!(store.read_with(cx, |s, _| s.draft_profile()), profile);
    let drafts_before = cx.update(|cx| DraftSlot::ALL.map(|slot| DraftsStore::global(cx).read(cx).draft(slot.key()).text));
    click(cx, window, "import-copy-draft");
    assert!(events.borrow().is_empty(), "aucun brouillon à ouvrir");
    assert_eq!(cx.update(|cx| DraftSlot::ALL.map(|slot| DraftsStore::global(cx).read(cx).draft(slot.key()).text)), drafts_before);
    assert!(label(cx, window, "import-notice").contains("The profile changed"));
    click(cx, window, "import-confirm");
    assert!(panel.read_with(cx, |p, _| !p.running()));
    assert_eq!(imported_threads(&check, &profile).unwrap().len(), 1, "le second fichier n'est pas importé");
    with_language(Language::French, || {
        assert!(label(cx, window, "import-notice").contains("Le profil a changé"));
    });
}

/// La fixture fictive se rend dans les deux langues, sans lecture ni écriture, et ses actions
/// d'import restent inertes : c'est elle que le coordinateur capture.
#[gpui_kit::test]
fn import_history_fixture_rendue_en_anglais_et_en_francais(cx: &mut TestAppContext) {
    let (window, panel) = open(cx, ImportHistoryPanel::fixture);
    assert!(label(cx, window, "import-native").contains("read-only archive"));
    assert_eq!(label(cx, window, ("import-report-skipped", 1usize)), "Isolated: line 14: unreadable JSON · line 31: incomplete last line");
    assert!(label(cx, window, ("import-report", 3usize)).contains("No conversation found"));
    assert_eq!(label(cx, window, ("import-adopted", 0usize)), "/fictif/worktrees/app-correctif");
    assert_eq!(label(cx, window, ("import-origin-choice", 0usize)), "Moved to /fictif/nouveau/app");
    with_language(Language::French, || {
        assert!(label(cx, window, "import-native").contains("archive en lecture seule"));
        assert_eq!(label(cx, window, ("import-report-skipped", 1usize)), "Isolées : ligne 14 : JSON illisible · ligne 31 : dernière ligne incomplète");
        assert!(label(cx, window, "import-summary").starts_with("3 fils importés · 0 déjà connus · 1 en échec"));
        assert_eq!(label(cx, window, ("import-adopted-note", 0usize)), "Gardé tel quel : Inser ne supprime jamais un worktree adopté.");
    });
    let before = panel.read_with(cx, |p, _| p.report().cloned());
    click(cx, window, "import-confirm");
    assert_eq!(panel.read_with(cx, |p, _| p.report().cloned()), before);
}
