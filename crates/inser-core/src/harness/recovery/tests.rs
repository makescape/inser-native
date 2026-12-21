//! Profils fictifs sous un dossier temporaire neuf : aucun profil réel n'est lu.
use super::*;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::atomic::Ordering;

struct Lab {
    _dir: tempfile::TempDir,
    /// Le dossier temporaire tel que donné (sous macOS, `/var` est un lien vers `/private/var`).
    root: PathBuf,
    source: PathBuf,
    data: PathBuf,
    destination: PathBuf,
    bash: PathBuf,
}

fn lab() -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let data = root.join("inser");
    fs::create_dir(&data).unwrap();
    Lab {
        source: root.join("termorcharness"),
        destination: data.join("orcharness"),
        bash: data.join("orcharness-bash"),
        data,
        root,
        _dir: dir,
    }
}

fn write(path: &Path, bytes: &[u8], mode: u32) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Un profil 0.2.x fictif : journal, verrou du daemon, réglages, une session, un exécutable.
fn legacy(lab: &Lab) {
    let s = &lab.source;
    write(&s.join("journal.sqlite3"), b"SQLite format 3\0fictif", 0o644);
    write(&s.join("journal.sqlite3-wal"), b"wal", 0o644);
    write(&s.join("termorcharnessd.lock"), b"", 0o644);
    write(&s.join(".termorcharness-data-owner"), b"owner", 0o600);
    write(&s.join("flags.json"), b"{}", 0o644);
    write(&s.join("providers.json"), br#"{"compte":"factice"}"#, 0o600);
    write(&s.join("mcp.json"), br#"{"servers":{}}"#, 0o644);
    write(&s.join("sessions/s1/transcript.jsonl"), b"{\"turn\":1}\n", 0o644);
    write(&s.join("runtimes/bin/outil"), b"#!/bin/sh\n", 0o755);
    fs::create_dir_all(s.join("vide")).unwrap();
}

/// Chaque entrée sans suivre les liens : type, droits, contenu, date de modification.
fn tree(root: &Path) -> BTreeMap<PathBuf, String> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            let rel = path.strip_prefix(root).unwrap().to_path_buf();
            let mode = meta.mode() & 0o7777;
            let value = if meta.file_type().is_symlink() {
                format!("lien {:?}", fs::read_link(&path).unwrap())
            } else if meta.is_dir() {
                stack.push(path);
                format!("dossier {mode:o} {}", meta.ino())
            } else if meta.is_file() {
                format!("fichier {mode:o} {:?} {}.{}", fs::read(&path).unwrap(), meta.mtime(), meta.mtime_nsec())
            } else {
                "spécial".into()
            };
            out.insert(rel, value);
        }
    }
    out
}

/// Le contenu des fichiers seulement, pour comparer une copie à sa source.
fn contents(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    tree(root)
        .into_keys()
        .filter(|rel| root.join(rel).is_file())
        .map(|rel| (rel.clone(), fs::read(root.join(rel)).unwrap()))
        .collect()
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o777
}

/// La langue est un réglage global : l'une ou l'autre version du message.
fn said(error: &str, english: &str, french: &str) -> bool {
    error.contains(english) || error.contains(french)
}

fn run(lab: &Lab) -> Result<(), String> {
    recover(&lab.source, &lab.destination, &lab.bash, &AtomicBool::new(false), |_| Ok(()))
}

#[test]
fn inspect_without_legacy_profile_changes_nothing() {
    let lab = lab();
    let before = tree(&lab.root);
    assert_eq!(inspect(&lab.source, &lab.destination, &lab.bash), Ok(Availability::NoLegacy));
    fs::create_dir(&lab.source).unwrap();
    write(&lab.source.join("flags.json"), b"{}", 0o644);
    let before_source = tree(&lab.root);
    assert_eq!(inspect(&lab.source, &lab.destination, &lab.bash), Ok(Availability::NoLegacy));
    assert_eq!(tree(&lab.root), before_source);
    assert_ne!(before, before_source);
}

#[test]
fn inspect_offers_then_reports_coexistence_without_writing() {
    let lab = lab();
    legacy(&lab);
    let before = tree(&lab.root);
    assert_eq!(inspect(&lab.source, &lab.destination, &lab.bash), Ok(Availability::Offered));
    assert_eq!(tree(&lab.root), before, "inspect ne crée rien");
    // Un profil Kernel déjà là, même vide : il reste celui qui sert.
    fs::create_dir(&lab.destination).unwrap();
    assert_eq!(inspect(&lab.source, &lab.destination, &lab.bash), Ok(Availability::Coexist));
    write(&lab.destination.join("journal.sqlite3"), b"kernel", 0o600);
    assert_eq!(inspect(&lab.source, &lab.destination, &lab.bash), Ok(Availability::Coexist));
}

#[test]
fn inspect_refuses_ambiguous_folders() {
    let lab = lab();
    legacy(&lab);
    // Un dossier déjà ouvert par un Kernel (orcli) n'est pas un profil historique sûr.
    write(&lab.source.join("termorch-kerneld.lock"), b"", 0o644);
    assert!(inspect(&lab.source, &lab.destination, &lab.bash).is_err());
    fs::remove_file(lab.source.join("termorch-kerneld.lock")).unwrap();
    // Un journal qui est un lien.
    fs::rename(lab.source.join("journal.sqlite3"), lab.root.join("ailleurs.sqlite3")).unwrap();
    std::os::unix::fs::symlink(lab.root.join("ailleurs.sqlite3"), lab.source.join("journal.sqlite3")).unwrap();
    assert!(inspect(&lab.source, &lab.destination, &lab.bash).is_err());
    // Une source qui est un lien.
    let other = lab.root.join("lien");
    std::os::unix::fs::symlink(&lab.source, &other).unwrap();
    assert!(inspect(&other, &lab.destination, &lab.bash).is_err());
}

#[test]
fn paths_must_be_absolute_distinct_and_not_nested() {
    let lab = lab();
    legacy(&lab);
    let alias = lab.root.join("alias");
    std::os::unix::fs::symlink(&lab.source, &alias).unwrap();
    let upper = PathBuf::from(lab.source.to_string_lossy().replace("termorcharness", "TERMORCHARNESS"));
    let cases: Vec<(PathBuf, PathBuf, PathBuf)> = vec![
        (PathBuf::from("termorcharness"), lab.destination.clone(), lab.bash.clone()),
        (lab.source.clone(), PathBuf::from("inser/orcharness"), lab.bash.clone()),
        (lab.source.clone(), lab.data.join("x/../orcharness"), lab.bash.clone()),
        (lab.source.clone(), lab.source.clone(), lab.bash.clone()),
        (lab.source.clone(), lab.source.join("orcharness"), lab.bash.clone()),
        (lab.source.clone(), lab.root.clone(), lab.bash.clone()),
        (lab.source.clone(), lab.destination.clone(), lab.destination.clone()),
        (lab.source.clone(), lab.destination.clone(), lab.source.clone()),
        (lab.source.clone(), lab.destination.clone(), lab.destination.join("bash")),
        // Alias par lien symbolique, racine réelle (`/private/var`) et casse.
        (lab.source.clone(), alias.join("orcharness"), lab.bash.clone()),
        (lab.source.clone(), lab.source.canonicalize().unwrap().join("x"), lab.bash.clone()),
        (lab.source.clone(), upper.join("x"), lab.bash.clone()),
    ];
    let before = tree(&lab.root);
    for (source, destination, bash) in cases {
        assert!(inspect(&source, &destination, &bash).is_err(), "{source:?} {destination:?} {bash:?}");
        let called = std::cell::Cell::new(false);
        let result = recover(&source, &destination, &bash, &AtomicBool::new(false), |_| {
            called.set(true);
            Ok(())
        });
        assert!(result.is_err(), "{source:?} {destination:?} {bash:?}");
        assert!(!called.get());
        assert_eq!(tree(&lab.root), before, "rien d'écrit pour {destination:?}");
    }
}

#[test]
fn recover_publishes_a_verified_private_copy_and_leaves_the_source_intact() {
    let lab = lab();
    legacy(&lab);
    let source_before = tree(&lab.source);
    let seen = std::cell::RefCell::new(None);
    recover(&lab.source, &lab.destination, &lab.bash, &AtomicBool::new(false), |staging| {
        // Sur le volume de destination, à côté d'elle, jamais à sa place ni dans la source.
        assert_eq!(staging.parent().unwrap().canonicalize().unwrap(), lab.data.canonicalize().unwrap());
        assert!(!lab.destination.exists());
        assert_eq!(mode(staging), 0o700);
        assert_eq!(contents(staging), contents(&lab.source));
        *seen.borrow_mut() = Some(staging.to_path_buf());
        Ok(())
    })
    .unwrap();
    assert!(seen.borrow().as_ref().is_some_and(|s| !s.exists()), "le dossier de préparation est devenu la destination");
    assert_eq!(tree(&lab.source), source_before, "la source est intacte, sans fichier ajouté");
    assert_eq!(contents(&lab.destination), contents(&lab.source));
    assert_eq!(names(&lab.data), ["orcharness"], "aucun reste à côté de la destination");
    // Droits privés, bit exécutable conservé.
    assert_eq!(mode(&lab.destination), 0o700);
    assert_eq!(mode(&lab.destination.join("sessions/s1")), 0o700);
    assert_eq!(mode(&lab.destination.join("vide")), 0o700);
    assert_eq!(mode(&lab.destination.join("mcp.json")), 0o600);
    assert_eq!(mode(&lab.destination.join("runtimes/bin/outil")), 0o700);
    assert_eq!(inspect(&lab.source, &lab.destination, &lab.bash), Ok(Availability::Coexist));
}

#[test]
fn replay_never_duplicates_nor_overwrites() {
    let lab = lab();
    legacy(&lab);
    run(&lab).unwrap();
    write(&lab.destination.join("journal.sqlite3"), b"nouveaux tours du Kernel", 0o600);
    let before = tree(&lab.root);
    let called = std::cell::Cell::new(false);
    let error = recover(&lab.source, &lab.destination, &lab.bash, &AtomicBool::new(false), |_| {
        called.set(true);
        Ok(())
    })
    .unwrap_err();
    assert!(error.contains(&lab.destination.display().to_string()), "{error}");
    assert!(!called.get());
    assert_eq!(tree(&lab.root), before);
}

#[test]
fn existing_destination_even_empty_is_never_replaced() {
    let lab = lab();
    legacy(&lab);
    fs::create_dir(&lab.destination).unwrap();
    let before = tree(&lab.root);
    assert!(run(&lab).is_err());
    assert_eq!(tree(&lab.root), before);
}

#[test]
fn busy_source_is_refused_before_any_write_then_resumes() {
    let lab = lab();
    legacy(&lab);
    let daemon = fs::File::open(lab.source.join("termorcharnessd.lock")).unwrap();
    daemon.try_lock().unwrap();
    let before = tree(&lab.root);
    let error = run(&lab).unwrap_err();
    assert!(said(&error, "termorcharness is using", "termorcharness utilise"), "{error}");
    assert_eq!(tree(&lab.root), before);
    drop(daemon);
    run(&lab).unwrap();
    assert_eq!(contents(&lab.destination), contents(&lab.source));
}

#[test]
fn concurrent_recovery_is_refused_before_any_write() {
    let lab = lab();
    legacy(&lab);
    let other = fs::File::open(&lab.data).unwrap();
    other.try_lock().unwrap();
    let before = tree(&lab.root);
    let error = run(&lab).unwrap_err();
    assert!(said(&error, "Another recovery", "Une autre reprise"), "{error}");
    assert_eq!(tree(&lab.root), before);
}

/// US50 · les deux verrous de la reprise (dossier parent, `termorcharnessd.lock`) sont rendus
/// explicitement à sa fin ([`crate::file_lock`]) : un enfant lancé pendant la reprise, qui garde une
/// copie des descripteurs jusqu'à son `exec`, ne fait ni croire à une autre reprise en cours ni
/// refuser termorcharness.
#[test]
fn locks_are_free_after_recovery_even_if_a_child_keeps_a_copy() {
    use crate::file_lock::testing::ForkedChild;
    let lab = lab();
    legacy(&lab);
    let mut child = None;
    recover(&lab.source, &lab.destination, &lab.bash, &AtomicBool::new(false), |_| {
        child = Some(ForkedChild::hold());
        Ok(())
    })
    .unwrap();
    let daemon = fs::File::open(lab.source.join("termorcharnessd.lock")).unwrap();
    let parent = fs::File::open(&lab.data).unwrap();
    // Les sondes rendent leurs verrous explicitement elles aussi : fermées seulement, un enfant
    // lancé par un autre fil pendant cette fenêtre les garderait, et la reprise suivante se
    // croirait doublée (« Another recovery ») au lieu de constater la destination.
    let probes = (
        daemon.try_lock().is_ok().then(|| crate::file_lock::Locked::held(&daemon)),
        parent.try_lock().is_ok().then(|| crate::file_lock::Locked::held(&parent)),
    );
    let free = (probes.0.is_some(), probes.1.is_some());
    drop(probes);
    drop((daemon, parent));
    let again = run(&lab).unwrap_err();
    child.expect("enfant lancé pendant la reprise").release();
    assert_eq!(free, (true, true), "verrous rendus, copies héritées encore ouvertes (daemon, dossier parent)");
    assert!(said(&again, "already exists", "existe déjà"), "{again}");
}

#[test]
fn unprovable_exclusivity_or_empty_journal_is_refused() {
    let lab = lab();
    legacy(&lab);
    fs::remove_file(lab.source.join("termorcharnessd.lock")).unwrap();
    let before = tree(&lab.root);
    let error = run(&lab).unwrap_err();
    assert!(error.contains("termorcharnessd.lock"), "{error}");
    assert_eq!(tree(&lab.root), before, "aucun verrou créé dans la source");
    write(&lab.source.join("termorcharnessd.lock"), b"", 0o644);
    write(&lab.source.join("journal.sqlite3"), b"", 0o644);
    let before = tree(&lab.root);
    let error = run(&lab).unwrap_err();
    assert!(said(&error, "No termorcharness data", "Aucune donnée termorcharness"), "{error}");
    assert_eq!(tree(&lab.root), before);
}

#[test]
fn links_and_special_files_block_before_writing() {
    let lab = lab();
    legacy(&lab);
    std::os::unix::fs::symlink("/usr/bin/true", lab.source.join("runtimes/bin/node")).unwrap();
    let before = tree(&lab.root);
    let error = run(&lab).unwrap_err();
    assert!(error.contains("node"), "l'obstacle est nommé : {error}");
    assert_eq!(tree(&lab.root), before);
    fs::remove_file(lab.source.join("runtimes/bin/node")).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(lab.source.join("sock")).unwrap();
    let before = tree(&lab.root);
    let error = run(&lab).unwrap_err();
    assert!(error.contains("sock"), "{error}");
    assert_eq!(tree(&lab.root), before);
}

#[test]
fn lack_of_space_blocks_before_writing() {
    let lab = lab();
    legacy(&lab);
    let before = tree(&lab.root);
    FREE_SPACE.with(|f| f.set(Some(0)));
    let result = run(&lab);
    FREE_SPACE.with(|f| f.set(None));
    let error = result.unwrap_err();
    assert!(said(&error, "Not enough space", "Pas assez d'espace"), "{error}");
    assert_eq!(tree(&lab.root), before);
}

#[test]
fn cancel_before_or_during_leaves_nothing_and_can_resume() {
    let lab = lab();
    legacy(&lab);
    let before = tree(&lab.root);
    let cancel = AtomicBool::new(true);
    let error = recover(&lab.source, &lab.destination, &lab.bash, &cancel, |_| Ok(())).unwrap_err();
    assert!(said(&error, "Recovery cancelled", "Reprise annulée"), "{error}");
    assert_eq!(tree(&lab.root), before);
    let cancel = AtomicBool::new(false);
    let result = recover(&lab.source, &lab.destination, &lab.bash, &cancel, |_| {
        cancel.store(true, Ordering::SeqCst);
        Ok(())
    });
    assert!(said(&result.unwrap_err(), "Recovery cancelled", "Reprise annulée"));
    assert_eq!(tree(&lab.root), before, "ni destination ni copie partielle");
    run(&lab).unwrap();
}

#[test]
fn failed_or_interrupted_preparation_leaves_no_destination() {
    let lab = lab();
    legacy(&lab);
    let before = tree(&lab.root);
    let error = recover(&lab.source, &lab.destination, &lab.bash, &AtomicBool::new(false), |_| Err("ouverture refusée".into()));
    assert_eq!(error, Err("ouverture refusée".into()));
    assert_eq!(tree(&lab.root), before);
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = recover(&lab.source, &lab.destination, &lab.bash, &AtomicBool::new(false), |_| panic!("interruption"));
    }));
    assert!(panicked.is_err());
    assert_eq!(tree(&lab.root), before);
    // Les verrous sont rendus : la reprise suivante aboutit.
    run(&lab).unwrap();
}

#[test]
fn preparation_adapts_only_the_copy() {
    let lab = lab();
    legacy(&lab);
    let source_before = tree(&lab.source);
    recover(&lab.source, &lab.destination, &lab.bash, &AtomicBool::new(false), |staging| {
        fs::write(staging.join("mcp.json"), b"adapte").map_err(|e| e.to_string())?;
        fs::write(staging.join("termorch-kerneld.lock"), b"").map_err(|e| e.to_string())
    })
    .unwrap();
    assert_eq!(fs::read(lab.destination.join("mcp.json")).unwrap(), b"adapte");
    assert!(lab.destination.join("termorch-kerneld.lock").is_file());
    assert_eq!(tree(&lab.source), source_before);
}

#[test]
fn destination_appearing_before_publication_is_never_overwritten() {
    let lab = lab();
    legacy(&lab);
    let result = recover(&lab.source, &lab.destination, &lab.bash, &AtomicBool::new(false), |_| {
        // Un autre processus réserve la destination pendant la préparation.
        fs::create_dir(&lab.destination).map_err(|e| e.to_string())
    });
    assert!(result.is_err());
    assert!(lab.destination.is_dir());
    assert!(names(&lab.destination).is_empty(), "le dossier vide n'est pas remplacé");
    assert_eq!(names(&lab.data), ["orcharness"], "la copie préparée est retirée");
}

#[test]
fn source_changed_during_preparation_is_refused() {
    let lab = lab();
    legacy(&lab);
    let result = recover(&lab.source, &lab.destination, &lab.bash, &AtomicBool::new(false), |_| {
        // Un écrivain qui ignore le verrou.
        fs::write(lab.source.join("sessions/s1/transcript.jsonl"), b"{\"turn\":2}\n").map_err(|e| e.to_string())
    });
    assert!(said(&result.unwrap_err(), "changed during the copy", "a changé pendant la copie"));
    assert!(names(&lab.data).is_empty());
}

#[test]
fn exclusive_rename_never_replaces_an_empty_folder() {
    let lab = lab();
    let (from, to) = (lab.data.join("a"), lab.data.join("b"));
    write(&from.join("f"), b"copie", 0o600);
    fs::create_dir(&to).unwrap();
    let ino = fs::metadata(&to).unwrap().ino();
    let error = macos::rename_exclusive(&from, &to).unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::EEXIST));
    assert_eq!(fs::metadata(&to).unwrap().ino(), ino);
    assert!(names(&to).is_empty());
    fs::remove_dir(&to).unwrap();
    macos::rename_exclusive(&from, &to).unwrap();
    assert_eq!(fs::read(to.join("f")).unwrap(), b"copie");
    assert!(!from.exists());
}

#[test]
fn leftover_of_a_crashed_attempt_is_ignored_and_kept() {
    let lab = lab();
    legacy(&lab);
    let leftover = lab.data.join(".orcharness.recovery-1-0");
    write(&leftover.join("journal.sqlite3"), b"partiel", 0o600);
    assert_eq!(inspect(&lab.source, &lab.destination, &lab.bash), Ok(Availability::Offered));
    run(&lab).unwrap();
    assert_eq!(fs::read(leftover.join("journal.sqlite3")).unwrap(), b"partiel");
    assert_eq!(contents(&lab.destination), contents(&lab.source));
}

fn compatible(lab: &Lab, version: &str) {
    use serde_json::json;
    let s = &lab.source;
    write(&s.join(".termorcharness-data-owner"), b"termorcharness data directory v1\n", 0o600);
    write(&s.join("termorcharnessd.lock"), b"", 0o600);
    write(&s.join("repos/folder-0123456789abcdef/HEAD"), b"ref: refs/heads/main\n", 0o600);
    write(&s.join("mcp.json"), br#"{"mcpServers":{"inert":{"command":"/usr/bin/false","args":["offline"],"disabled":true}}}"#, 0o600);
    let db = rusqlite::Connection::open(s.join(JOURNAL)).unwrap();
    db.execute_batch("PRAGMA user_version=1; CREATE TABLE events(seq INTEGER PRIMARY KEY, task_id TEXT NOT NULL, kind TEXT NOT NULL, payload TEXT NOT NULL)").unwrap();
    let data = json!({
        "termorcharnessVersion":version, "instance":"codex","account":"default","commonDir":null,"inPlace":true,
        "worktree":lab.root.join("project"), "repo":lab.root.join("project"), "gitDir":s.join("repos/folder-0123456789abcdef"),
        "checkpointRef":"refs/termorcharness/checkpoints/test",
    });
    db.execute("INSERT INTO events VALUES(1,'test','task.created',?1)", [data.to_string()]).unwrap();
    db.execute("INSERT INTO events VALUES(2,'test','engine.message',?1)", [json!({"text":s.display().to_string()}).to_string()]).unwrap();
}

#[test]
fn migrate_updates_only_the_copied_private_repository_and_inert_server() {
    let lab = lab();
    compatible(&lab, "0.2.23");
    let before = tree(&lab.source);
    recover(&lab.source, &lab.destination, &lab.bash, &AtomicBool::new(false), |copy| {
        let ids = convert::prepare(copy, &lab.source, &lab.destination)?;
        assert_eq!(ids, ["test"]);
        Ok(())
    }).unwrap();
    assert_eq!(before, tree(&lab.source));
    let db = rusqlite::Connection::open(lab.destination.join(JOURNAL)).unwrap();
    let text = |seq| db.query_row("SELECT payload FROM events WHERE seq=?1", [seq], |r| r.get::<_, String>(0)).unwrap();
    let load = |seq| serde_json::from_str::<serde_json::Value>(&text(seq)).unwrap();
    assert_eq!(load(1)["gitDir"], serde_json::json!(lab.destination.join("repos/folder-0123456789abcdef")));
    assert_eq!(load(1)["checkpointRef"], "refs/termorcharness/checkpoints/test");
    assert_eq!(load(2)["text"], lab.source.display().to_string());
    let mcp: serde_json::Value = serde_json::from_slice(&fs::read(lab.destination.join("mcp.json")).unwrap()).unwrap();
    assert_eq!(mcp, serde_json::json!({"mcp":{"servers":{"inert":{"type":"local","command":["/usr/bin/false","offline"],"disabled":true}}}}));
}

#[test]
fn migrate_refuses_unknown_origins_and_sensitive_translations_without_echoing_data() {
    for case in ["older","future","invalid","enabled","rights","path","driver","twice","unmarked","hidden"] {
        let lab = lab();
        compatible(&lab, match case { "older" => "0.2.1", "future" => "0.2.24", _ => "0.2.23" });
        let s = &lab.source;
        let db = rusqlite::Connection::open(s.join(JOURNAL)).unwrap();
        match case {
            "invalid" => write(&s.join("mcp.json"), b"private-test-value", 0o600),
            "enabled" => write(&s.join("mcp.json"), br#"{"mcpServers":{"private-test-value":{"command":"abc"}}}"#, 0o600),
            "rights" => write(&s.join("mcp.json"), br#"{"mcpServers":{"x":{"command":"abc","disabled":true,"termorcharness":{"network":true}}}}"#, 0o600),
            "path" => { db.execute("UPDATE events SET payload=json_set(payload,'$.gitDir',?1) WHERE seq=1", [s.join("repos/../private-test-value").display().to_string()]).unwrap(); }
            "driver" => { db.execute("UPDATE events SET payload=json_set(payload,'$.instance','private-test-value') WHERE seq=1", []).unwrap(); }
            "twice" => { db.execute("INSERT INTO events SELECT 3, task_id, kind, payload FROM events WHERE seq=1", []).unwrap(); }
            "unmarked" => fs::remove_file(s.join(".termorcharness-data-owner")).unwrap(),
            "hidden" => { db.execute("UPDATE events SET payload=json_set(payload,'$.worktree',?1) WHERE seq=1", [s.join("worktrees/x").display().to_string()]).unwrap(); }
            _ => {}
        }
        drop(db);
        let before = tree(s);
        let err = recover(s, &lab.destination, &lab.bash, &AtomicBool::new(false), |copy| {
            convert::prepare(copy, s, &lab.destination).map(drop)
        }).unwrap_err();
        assert!(!err.contains("private-test-value"), "{case}");
        assert_eq!(tree(s), before);
        assert!(names(&lab.data).is_empty());
    }
}

#[test]
fn the_lock_cannot_be_a_pipe() {
    use std::os::unix::ffi::OsStrExt;
    let lab = lab();
    legacy(&lab);
    let path = lab.source.join(LEGACY_LOCK);
    fs::remove_file(&path).unwrap();
    let pipe = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: chemin terminé par NUL et dossier temporaire à ce seul essai.
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    assert!(run(&lab).is_err());
    assert!(!lab.destination.exists());
}
