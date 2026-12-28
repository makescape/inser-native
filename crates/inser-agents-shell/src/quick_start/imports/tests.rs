//! Panneau d'import (US34) dans une vraie fenêtre GPUI de test, sur des fichiers synthétiques
//! écrits dans des dossiers temporaires neufs ; le stockage est en mémoire ou temporaire. Les
//! fenêtres du système (choix de fichiers) ne sont pas ouvertes : les chemins sont passés comme
//! elles les rendraient.

use super::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, Entity, TestAppContext, WindowBounds, WindowOptions, size};
use inser_agents::compose::drafts::{Draft, NEW_DRAFT};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::persist::imports::run_import;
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
        assert_eq!(label(cx, window, ("import-message", 1usize)), "Message 2 · Agent : Page relue.");
        click(cx, window, ("import-message", 1usize));
        assert_eq!(label(cx, window, ("import-message", 1usize)), "Message 2 · Agent, choisi : Page relue.");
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

#[gpui_kit::test]
fn dev_ins_244_seuls_les_octets_de_l_apercu_peuvent_etre_importes(cx: &mut TestAppContext) {
    let c = Corpus::new();
    let before = codex("meme", "/fictif/app", "Question", "AMBRE");
    let file = c.file("variable.jsonl", &before);
    let hidden = c.file("outil.jsonl", &codex("outil", "/fictif/app", "Autre", "OK"));
    let bad = c.file("illisible.jsonl", "{\n");
    let other = c.file("stable.jsonl", &claude("meme", "/fictif/app", "Stable", "CLAUDE"));
    let data = tempfile::tempdir().unwrap();
    let storage = Storage::dir(data.path());
    let (window, panel) = open(cx, move |cx| ImportHistoryPanel::new(storage, "kernel-test", vec![], cx));
    panel.update(cx, |p, cx| {
        p.add_sources(HistoryProvider::Codex, vec![file.clone(), hidden.clone(), bad.clone()], cx);
        p.add_sources(HistoryProvider::Claude, vec![other], cx);
        p.set_origin("/fictif/app", Some(OriginChoice::Keep), cx);
    });
    cx.run_until_parked();
    assert!(panel.read_with(cx, |p, _| p.can_import()));

    let after = before.replace("AMBRE", "ROUGE");
    assert_eq!(before.len(), after.len());
    std::fs::write(&file, after).unwrap();
    let tool = std::fs::read_to_string(&hidden).unwrap();
    let changed = tool.replace("shell", "other");
    assert_ne!(tool, changed);
    assert_eq!(tool.len(), changed.len());
    std::fs::write(hidden, changed).unwrap();
    std::fs::write(bad, codex("repare", "/fictif/app", "Lisible", "OK")).unwrap();
    let originals = c.snapshot();
    click(cx, window, "import-confirm");
    let disk = || Storage::dir(data.path());
    let threads = imported_threads(&disk(), "kernel-test").unwrap();
    assert_eq!(threads.len(), 1, "seule la source inchangée est approuvée");
    assert_eq!(threads[0].provider, HistoryProvider::Claude);
    for i in 0usize..3 {
        assert!(label(cx, window, ("import-report", i)).contains("changed since the preview"));
    }
    with_language(Language::French, || {
        assert!(label(cx, window, ("import-report", 0usize)).contains("a changé depuis l’aperçu"));
    });
    click(cx, window, "import-confirm");
    assert_eq!(imported_threads(&disk(), "kernel-test").unwrap().len(), 4);
    let thread = load_thread(&disk(), "kernel-test", HistoryProvider::Codex, "meme").unwrap();
    assert_eq!(thread.messages[1].text, "ROUGE");
    assert_eq!(originals, c.snapshot());
}

#[gpui_kit::test]
fn dev_ins_244_une_divergence_dans_le_lot_ou_a_la_relecture_ne_detruit_pas_l_archive(cx: &mut TestAppContext) {
    let c = Corpus::new();
    let first = codex("fil", "/fictif/app", "Question", "PISTACHE");
    let fork = first.replace("PISTACHE", "FRAMBOISE");
    let extension = codex("fil", "/fictif/app", "Suite", "SUITE");
    let file = c.file("initial.jsonl", &first);
    let conflict = c.file("divergent.jsonl", &format!("{fork}{extension}"));
    let data = tempfile::tempdir().unwrap();
    let disk = || Storage::dir(data.path());
    let (window, panel) = imported(cx, disk(), vec![file, conflict]);
    let read = || load_thread(&disk(), "kernel-test", HistoryProvider::Codex, "fil").unwrap();
    let saved = read();
    assert_eq!(saved.messages.len(), 2);
    assert_eq!(saved.messages[1].text, "PISTACHE");
    assert!(label(cx, window, ("import-report", 1usize)).contains("archive was kept"));
    with_language(Language::French, || {
        assert!(label(cx, window, ("import-report", 1usize)).contains("L’archive a été conservée"));
    });
    let mut plan = panel.read_with(cx, |p, _| p.plan());
    plan.sources.truncate(1);
    let mut again = |text: &str| {
        plan.sources[0].path = c.file("autre.jsonl", text);
        let originals = c.snapshot();
        let reply = run_import(&disk(), &plan, &mut |_| true);
        assert_eq!(originals, c.snapshot());
        reply.entries[0].outcome.code()
    };
    assert_eq!(again(&fork), "failed:divergent");
    // Une ligne d'outil écartée peut avoir changé sans modifier un seul message lu.
    assert_eq!(again(&format!("{}{extension}", first.replace("shell", "other"))), "failed:divergent");
    assert_eq!(read(), saved);
    assert_eq!(again(&format!("{first}{extension}")), "updated");
    let longer = read();
    assert_eq!(longer.messages.len(), 4);
    assert_eq!(again(&fork), "failed:divergent");
    assert_eq!(again(&first), "kept-newer");
    assert_eq!(read(), longer);
    assert_eq!(imported_threads(&disk(), "kernel-test").unwrap().len(), 1);
}

#[gpui_kit::test]
fn dev_ins_245_texte_ou_piece_apparus_dans_la_place_libre_restent_intacts(cx: &mut TestAppContext) {
    use inser_agents::compose::storage::StoreName;
    let c = Corpus::new();
    let file = c.file("archive.jsonl", &codex("fil", "/fictif/app", "Question", "JADE"));
    let data = tempfile::tempdir().unwrap();
    let (window, _) = imported(cx, Storage::dir(data.path()), vec![file]);
    cx.update(|cx| set_local_store(cx, LocalStore::dir(data.path())));
    click(cx, window, ("import-thread", 0usize));
    click(cx, window, ("import-message", 0usize));
    let external = LocalStore::dir(data.path());
    for (key, saved) in [
        ("new", json!({"text":"plus récent","files":[]})),
        ("new#fichiers", json!([{"name":"existant.txt","content":"AA==","size":1}])),
        ("new#extraits", json!({"task":"new","version":1,"pieces":[]})),
    ] {
        external.put(StoreName::Drafts, key, &saved).unwrap();
        click(cx, window, "import-copy-draft");
        assert_eq!(external.all(StoreName::Drafts).unwrap(), vec![(key.to_string(), saved)]);
        assert_eq!(label(cx, window, "import-copy-draft"), "Copy into a new draft (1)");
        assert!(cx.update(|cx| DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text.is_empty()));
        external.delete(StoreName::Drafts, key).unwrap();
    }
    click(cx, window, "import-copy-draft");
    assert_eq!(external.len(StoreName::Drafts), 1);
    assert_eq!(label(cx, window, "import-copy-draft"), "Copy into a new draft (0)");
}

#[gpui_kit::test]
fn dev_ins_245_brouillon_deja_ecrit_au_signal_d_ouverture(cx: &mut TestAppContext) {
    use inser_agents::compose::storage::StoreName;
    let c = Corpus::new();
    let file = c.file("archive.jsonl", &codex("fil", "/fictif/app", "Question", "VIOLET"));
    let data = tempfile::tempdir().unwrap();
    let (window, panel) = imported(cx, Storage::dir(data.path()), vec![file]);
    let observed = Rc::new(RefCell::new(Vec::new()));
    let writes = observed.clone();
    let path = data.path().to_owned();
    cx.update(|cx| {
        set_local_store(cx, LocalStore::dir(&path));
        DraftsStore::global(cx).update(cx, |d, _| d.save_delay = std::time::Duration::from_secs(30));
        cx.subscribe(&panel, move |_, e: &ImportPanelEvent, _| {
            let ImportPanelEvent::OpenDraft { slot, .. } = e;
            let stored = LocalStore::dir(&path).all(StoreName::Drafts).unwrap();
            assert_eq!(stored.len(), 1, "l'ouverture ne peut pas précéder l'écriture");
            assert_eq!(stored[0].0, slot.key());
            assert!(stored[0].1.get("fichiers_en_cours").is_none());
            writes.borrow_mut().push(stored[0].1["text"].as_str().unwrap().to_string());
        }).detach();
    });
    click(cx, window, ("import-thread", 0usize));
    click(cx, window, ("import-message", 1usize));
    click(cx, window, "import-copy-draft");
    assert_eq!(observed.borrow().len(), 1);
    let drafts = cx.update(|cx| cx.new(|_| DraftsStore::default()));
    drafts.update(cx, |d, cx| d.load(cx));
    let text = drafts.read_with(cx, |d, _| d.draft(NEW_DRAFT).text);
    assert_eq!(observed.borrow()[0], text);
    assert!(text.contains("VIOLET") && !text.contains("Question"));
}

#[gpui_kit::test]
fn dev_ins_245_refus_du_disque_reessaie_sans_ouverture_ni_doublon(cx: &mut TestAppContext) {
    use inser_agents::compose::storage::StoreName;
    let c = Corpus::new();
    let file = c.file("archive.jsonl", &codex("fil", "/fictif/app", "Question", "JADE"));
    let data = tempfile::tempdir().unwrap();
    let (window, panel) = imported(cx, Storage::dir(data.path()), vec![file]);
    let blocked = data.path().join("drafts");
    std::fs::write(&blocked, "dossier indisponible").unwrap();
    let events = Rc::new(RefCell::new(Vec::new()));
    let opened = events.clone();
    cx.update(|cx| {
        set_local_store(cx, LocalStore::dir(data.path()));
        cx.subscribe(&panel, move |_, e: &ImportPanelEvent, _| opened.borrow_mut().push(e.clone())).detach();
    });
    click(cx, window, ("import-thread", 0usize));
    click(cx, window, "import-recent");
    let text = label(cx, window, "import-recent-preview");
    click(cx, window, "import-recent-confirm");
    assert!(events.borrow().is_empty(), "aucun succès sur un stockage indisponible");
    assert_eq!(label(cx, window, "import-recent-preview"), text);
    assert!(label(cx, window, "import-notice").contains("could not be saved"));
    with_language(Language::French, || assert!(label(cx, window, "import-notice").contains("Réessaie")));
    assert!(cx.update(|cx| DraftSlot::ALL.into_iter().all(|slot| DraftsStore::global(cx).read(cx).draft(slot.key()).text.is_empty())));
    std::fs::rename(blocked, data.path().join("obstacle")).unwrap();
    click(cx, window, "import-recent-confirm");
    assert_eq!(events.borrow().len(), 1);
    let persisted = LocalStore::dir(data.path()).all(StoreName::Drafts).unwrap();
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].0, NEW_DRAFT);
    assert_eq!(persisted[0].1["text"], text);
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

#[gpui_kit::test]
fn import_history_reimport_relit_le_fil_ouvert_et_invalide_les_anciens_indices(cx: &mut TestAppContext) {
    let c = Corpus::new();
    let first = codex("mixte", "/fictif/app", "Ancienne question.", "Réponse.");
    let path = c.file("mixte.jsonl", &first);
    let (window, panel) = imported(cx, Storage::memory(), vec![path.clone()]);
    click(cx, window, ("import-thread", 0usize));
    click(cx, window, ("import-message", 0usize));
    assert_eq!(label(cx, window, "import-copy-draft"), "Copy into a new draft (1)");
    let data = first + &jsonl(&[
        json!({"type":"session_meta","payload":{"session_id":"mixte","cwd":"/fictif/app"}}),
        json!({"type":"event_msg","payload":{"type":"user_message","message":"Nouvelle question."}}),
        json!({"type":"response_item","payload":{"type":"message","role":"assistant",
            "content":[{"type":"output_text","text":"Réponse."}]}}),
    ]);
    std::fs::write(&path, &data).unwrap();
    panel.update(cx, |p, cx| p.refresh(cx));
    cx.run_until_parked();
    click(cx, window, "import-confirm");
    assert_eq!(label(cx, window, ("import-message", 0usize)), "Message 1 · You: Ancienne question.");
    assert_eq!(label(cx, window, ("import-message", 2usize)), "Message 3 · You: Nouvelle question.");
    assert_eq!(label(cx, window, "import-copy-draft"), "Copy into a new draft (0)");
    assert_eq!(std::fs::read_to_string(path).unwrap(), data);
}

#[gpui_kit::test]
fn import_history_deplie_le_texte_masque_sans_selectionner_ni_copier(cx: &mut TestAppContext) {
    let c = Corpus::new();
    let secret = format!("ghp_{}", "t9".repeat(12));
    let answer = format!("{} {secret} Suite à relire.", "é ".repeat(MESSAGE_PREVIEW_CHARS / 2));
    let path = c.file("detail.jsonl", &codex("long", "/fictif/app", "Question.", &answer));
    let files = c.snapshot();
    let (window, _) = imported(cx, Storage::memory(), vec![path]);
    click(cx, window, ("import-thread", 0usize));
    let (message, toggle) = (("import-message", 1usize), ("import-toggle-message", 1usize));
    assert!(!present(cx, window, ("import-toggle-message", 0usize)));
    assert!(!label(cx, window, message).contains("Suite à relire."));
    assert_eq!(label(cx, window, toggle), "Show full message");
    click(cx, window, toggle);
    let shown = label(cx, window, message);
    assert!(shown.contains("[REDACTED] Suite à relire.") && !shown.contains(&secret));
    assert_eq!(label(cx, window, "import-copy-draft"), "Copy into a new draft (0)");
    click(cx, window, message);
    with_language(Language::French, || {
        assert_eq!(label(cx, window, toggle), "Réduire");
        click(cx, window, toggle);
        assert_eq!(label(cx, window, toggle), "Afficher tout le message");
    });
    assert_eq!(label(cx, window, "import-copy-draft"), "Copy into a new draft (1)");
    click(cx, window, "import-copy-draft");
    let copied = cx.update(|cx| DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text);
    assert!(copied.contains("[REDACTED] Suite à relire.") && !copied.contains(&secret));
    assert!(!copied.contains("Question."), "le titre ne doit pas réintroduire la question non choisie");
    click(cx, window, toggle);
    click(cx, window, "import-close-thread");
    click(cx, window, ("import-thread", 0usize));
    assert_eq!(label(cx, window, toggle), "Show full message");
    assert_eq!(c.snapshot(), files);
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
    click(cx, window, "import-recent");
    let tail = label(cx, window, "import-recent-preview");
    assert!(tail.contains("> Question 98.") && tail.ends_with("> Réponse 100."));
    assert!(!tail.contains("Réponse 97."));
    click(cx, window, "import-recent-cancel");
    assert!(!present(cx, window, ("import-message", PAGE)), "l’aperçu ne change pas la page");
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

#[gpui_kit::test]
fn import_history_derniers_echanges_apercu_exact_annulable_et_accessible(cx: &mut TestAppContext) {
    let c = Corpus::new();
    let source = (1..=4).map(|i| codex("identite", "/fictif/app", &format!("Question {i}"), &format!("Réponse {i}"))).collect::<String>();
    let file = c.file("prive.jsonl", &source);
    let (window, _) = imported(cx, Storage::memory(), vec![file.clone()]);
    click(cx, window, ("import-thread", 0usize));
    click(cx, window, ("import-message", 0usize));
    assert_eq!(label(cx, window, "import-recent"), "Continue from recent exchanges");
    let draft = |cx: &mut TestAppContext| cx.update(|cx| DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text);
    click(cx, window, "import-recent");
    assert!(label(cx, window, "import-recent-count").starts_with("Messages 3–8 of 8"));
    assert!(label(cx, window, "import-recent-limits").contains("3 exchanges"));
    assert!(draft(cx).is_empty());
    click(cx, window, "import-recent-cancel");
    assert!(draft(cx).is_empty());
    assert_eq!(label(cx, window, "import-copy-draft"), "Copy into a new draft (1)");
    with_language(Language::French, || {
        assert_eq!(label(cx, window, "import-recent"), "Reprendre les derniers échanges");
        click(cx, window, "import-recent");
        let preview = label(cx, window, "import-recent-preview");
        let expected = (2..=4).map(|i| format!("\n\nToi :\n> Question {i}\n\nAgent :\n> Réponse {i}")).collect::<String>();
        assert_eq!(preview, format!("Extraits d’une conversation Codex importée{expected}"));
        assert!(label(cx, window, "import-recent-count").contains(&format!("{}/20000", preview.chars().count())));
        assert!(label(cx, window, "import-recent-note").contains("Aucun envoi"));
        assert_eq!(label(cx, window, "import-recent-confirm"), "Créer le brouillon");
        assert_eq!(label(cx, window, "import-recent-cancel"), "Annuler");
        cx.simulate_window_resize(window, size(px(320.), px(240.)));
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            for id in ["import-recent-cancel", "import-recent-confirm"] {
                let bounds = w.find(id).bounds();
                assert!(bounds.left() >= px(0.) && bounds.right() <= px(320.) && bounds.top() >= px(0.) && bounds.bottom() <= px(240.));
            }
            assert_eq!(w.find("import-recent-cancel").focused(), Some(true));
            w.press("tab", cx);
            assert_eq!(w.find("import-recent-confirm").focused(), Some(true));
            w.press("enter", cx);
        }).unwrap();
        cx.run_until_parked();
        assert_eq!(draft(cx), preview);
    });
    assert_eq!(std::fs::read_to_string(file).unwrap(), source);
}

#[gpui_kit::test]
fn import_history_derniers_echanges_indique_troncatures_et_refuse_de_couper_un_echange(cx: &mut TestAppContext) {
    let c = Corpus::new();
    let secret = format!("ghp_{}", "z8".repeat(12));
    let long = format!("{secret} {}", "é".repeat(16_200));
    let source = codex("borne", "/fictif/app", "Ancienne", &"ç".repeat(5_000))
        + &codex("borne", "/fictif/app", "Question récente", &long) + "{\n";
    let file = c.file("borne.jsonl", &source);
    let (window, _) = imported(cx, Storage::memory(), vec![file]);
    click(cx, window, ("import-thread", 0usize));
    click(cx, window, ("import-message", 3usize));
    assert_eq!(label(cx, window, ("import-truncated", 3usize)), "Message shortened during import.");
    click(cx, window, "import-recent");
    let text = label(cx, window, "import-recent-preview");
    assert!(text.contains("Question récente") && text.contains("[REDACTED]") && text.ends_with('…'));
    assert!(!text.contains("Ancienne") && !text.contains(&secret));
    assert!(label(cx, window, "import-recent-count").starts_with("Messages 3–4 of 4"));
    assert_eq!(label(cx, window, "import-recent-truncated"), "Shortened during import · 4");
    assert_eq!(label(cx, window, "import-recent-omitted"), "Skipped source records · 1. This archive may be incomplete.");
    with_language(Language::French, || {
        assert_eq!(label(cx, window, "import-recent-truncated"), "Messages tronqués à l’import · 4");
        assert!(label(cx, window, "import-recent-omitted").contains("archive peut être incomplète"));
    });
}

#[gpui_kit::test]
fn import_history_derniers_echanges_ne_decoupe_pas_un_echange_trop_long(cx: &mut TestAppContext) {
    let c = Corpus::new();
    let file = c.file("trop-long.jsonl", &codex("trop-long", "/fictif/app", &"é".repeat(5_000), &"ç".repeat(16_000)));
    let (window, _) = imported(cx, Storage::memory(), vec![file]);
    click(cx, window, ("import-thread", 0usize));
    click(cx, window, "import-recent");
    assert!(label(cx, window, "import-recent-unavailable").contains("Choose individual messages"));
    assert!(!present(cx, window, "import-recent-confirm"));
    assert!(!present(cx, window, "import-recent-preview"));
    assert!(cx.update(|cx| DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text.is_empty()));
}

#[gpui_kit::test]
fn import_history_derniers_echanges_refuse_apres_un_reimport_dans_un_autre_panneau(cx: &mut TestAppContext) {
    let c = Corpus::new();
    let file = c.file("change.jsonl", &codex("identite", "/fictif/app", "Avant", "Réponse initiale"));
    let storage = Storage::memory();
    let (window, panel) = imported(cx, storage.clone(), vec![file.clone()]);
    click(cx, window, ("import-thread", 0usize));
    click(cx, window, "import-recent");
    let plan = panel.read_with(cx, |p, _| p.plan());
    let original = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, original + &codex("identite", "/fictif/app", "Après", "Autre réponse")).unwrap();
    assert_eq!(run_import(&storage, &plan, &mut |_| true).entries[0].outcome, ItemOutcome::Updated);
    click(cx, window, "import-recent-confirm");
    assert!(label(cx, window, "import-notice").contains("archive changed"));
    assert!(!present(cx, window, "import-recent-preview"));
    assert!(cx.update(|cx| DraftsStore::global(cx).read(cx).draft(NEW_DRAFT).text.is_empty()));
    click(cx, window, ("import-thread", 0usize));
    click(cx, window, "import-recent");
    assert!(label(cx, window, "import-recent-preview").contains("Autre réponse"));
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
    click(cx, window, "import-recent");
    store.update(cx, |s, cx| {
        s.rpc_protocol = Some(2);
        cx.notify();
    });
    assert_ne!(store.read_with(cx, |s, _| s.draft_profile()), profile);
    let drafts_before = cx.update(|cx| DraftSlot::ALL.map(|slot| DraftsStore::global(cx).read(cx).draft(slot.key()).text));
    click(cx, window, "import-recent-confirm");
    assert!(events.borrow().is_empty());
    assert!(label(cx, window, "import-notice").contains("The profile changed"));
    click(cx, window, "import-recent-cancel");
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
