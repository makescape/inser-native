//! Surveillance locale : `notify` (ReadDirectoryChangesW sous Windows),
//! événements regroupés par `notify-debouncer-mini`.

use crate::tr_format;
use std::collections::BTreeSet;
use std::path::{Component, Path};
use std::sync::Arc;
use std::time::Duration;

use notify_debouncer_mini::notify::{RecommendedWatcher, RecursiveMode};
use notify_debouncer_mini::{new_debouncer, DebounceEventResult, DebouncedEventBatch, Debouncer};

use super::{BackendError, Result, WatchEvent, WatchHandle, WatchSink};

const DEBOUNCE: Duration = Duration::from_millis(200);

/// Dossiers dont le contenu change en masse sans intérêt pour l'éditeur.
/// Le dossier lui-même reste signalé (création, suppression).
const HEAVY_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "__pycache__",
    ".venv",
    ".next",
    ".turbo",
    ".gradle",
];

/// Ce qui, dans `.git`, change l'état affiché : branche, index, références.
fn is_relevant_git_internal(rest: &[String]) -> bool {
    match rest {
        [] => true,
        [name] => {
            matches!(
                name.as_str(),
                "HEAD"
                    | "index"
                    | "MERGE_HEAD"
                    | "REBASE_HEAD"
                    | "CHERRY_PICK_HEAD"
                    | "packed-refs"
            )
        }
        [first, ..] => first == "refs" && !rest.last().is_some_and(|n| n.ends_with(".lock")),
    }
}

/// Faux si l'événement sur `path` ne doit pas remonter.
pub(super) fn keep(root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else {
        return true;
    };
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    keep_parts(&parts)
}

/// Même règle, sur les composants d'un chemin relatif à la racine.
pub(super) fn keep_parts(parts: &[String]) -> bool {
    for (i, part) in parts.iter().enumerate() {
        let is_last = i + 1 == parts.len();
        if part == ".git" {
            return is_relevant_git_internal(&parts[i + 1..]);
        }
        if !is_last && HEAVY_DIRS.contains(&part.as_str()) {
            return false;
        }
    }
    true
}

pub(super) struct LocalWatch {
    _debouncer: Debouncer<RecommendedWatcher>,
}

impl WatchHandle for LocalWatch {}

pub(super) fn watch(root: &Path, sink: Arc<dyn WatchSink>) -> Result<LocalWatch> {
    if !root.is_dir() {
        return Err(BackendError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            tr_format!("Folder not found: {}", "dossier introuvable : {}", root.display()),
        )));
    }
    let filter_root = root.to_path_buf();
    let mut debouncer = new_debouncer(DEBOUNCE, move |result: DebounceEventResult| {
        let event = match result {
            Ok(DebouncedEventBatch::Events(events)) => {
                let paths: BTreeSet<String> = events
                    .into_iter()
                    .filter(|e| keep(&filter_root, &e.path))
                    .map(|e| e.path.to_string_lossy().into_owned())
                    .collect();
                if paths.is_empty() {
                    return;
                }
                WatchEvent {
                    paths: paths.into_iter().collect(),
                    rescan: false,
                }
            }
            // Événements perdus ou erreur du système : tout est à revoir.
            _ => WatchEvent {
                paths: Vec::new(),
                rescan: true,
            },
        };
        sink.event(event);
    })
    .map_err(|e| BackendError::Other(e.to_string()))?;
    debouncer
        .watcher()
        .watch(root, RecursiveMode::Recursive)
        .map_err(|e| BackendError::Other(e.to_string()))?;
    Ok(LocalWatch {
        _debouncer: debouncer,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::Mutex;

    #[test]
    fn filters_git_internals_and_heavy_dirs() {
        let root = Path::new("/w");
        let k = |rel: &str| keep(root, &root.join(rel));
        assert!(k("src/main.rs"));
        assert!(k("node_modules"));
        assert!(!k("node_modules/react/index.js"));
        assert!(!k("crates/a/target/debug/x"));
        assert!(k(".git/HEAD"));
        assert!(k(".git/index"));
        assert!(k(".git/refs/heads/main"));
        assert!(!k(".git/refs/heads/main.lock"));
        assert!(!k(".git/index.lock"));
        assert!(!k(".git/objects/ab/cdef"));
        assert!(!k(".git/logs/HEAD"));
        assert!(!k(".git/FETCH_HEAD"));
        // Dépôt imbriqué : mêmes règles.
        assert!(k("sub/.git/index"));
        assert!(!k("sub/.git/objects/ab/cd"));
    }

    #[derive(Default)]
    struct Collect(Mutex<Vec<WatchEvent>>);

    impl WatchSink for Collect {
        fn event(&self, event: WatchEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    impl Collect {
        fn wait_for(&self, path: &Path) -> bool {
            let needle = path.to_string_lossy().into_owned();
            crate::test_wait::until(Duration::from_millis(50), || {
                self.0
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|e| e.paths.contains(&needle))
            })
        }

        fn seen(&self, path: &Path) -> bool {
            let needle = path.to_string_lossy().into_owned();
            self.0
                .lock()
                .unwrap()
                .iter()
                .any(|e| e.paths.contains(&needle))
        }

        fn clear(&self) {
            self.0.lock().unwrap().clear();
        }
    }

    #[test]
    fn detects_create_modify_delete() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        let sink = Arc::new(Collect::default());
        let _watch = watch(root, sink.clone()).unwrap();
        // Laisse au système le temps d'armer la surveillance.
        std::thread::sleep(Duration::from_millis(300));

        let file = root.join("a.txt");
        fs::write(&file, "one").unwrap();
        let heavy = root.join("node_modules").join("pkg").join("i.js");
        fs::write(&heavy, "x").unwrap();
        assert!(
            sink.wait_for(&file),
            "création non vue : {:?}",
            sink.0.lock().unwrap()
        );
        assert!(!sink.seen(&heavy));

        sink.clear();
        fs::write(&file, "two, longer").unwrap();
        assert!(sink.wait_for(&file), "modification non vue");

        sink.clear();
        fs::remove_file(&file).unwrap();
        assert!(sink.wait_for(&file), "suppression non vue");

        sink.clear();
        let nested = root.join("deep").join("er").join("b.rs");
        fs::create_dir_all(nested.parent().unwrap()).unwrap();
        fs::write(&nested, "fn x() {}").unwrap();
        assert!(sink.wait_for(&nested), "fichier imbriqué non vu");
    }

    #[test]
    fn dropping_the_handle_stops_events() {
        let dir = tempfile::tempdir().unwrap();
        let sink = Arc::new(Collect::default());
        let handle = watch(dir.path(), sink.clone()).unwrap();
        drop(handle);
        fs::write(dir.path().join("late.txt"), "x").unwrap();
        std::thread::sleep(Duration::from_millis(600));
        assert!(sink.0.lock().unwrap().is_empty());
    }
}
