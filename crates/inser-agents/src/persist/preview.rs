//! Seules les interdictions survivent au changement de profil. Aucun droit de lancer.
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use super::Storage;

const KEY: &str = "inser.agents.previewRoots";
const LIMIT: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    revision: u64,
    paths: BTreeSet<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Index {
    format: u32,
    sources: BTreeMap<String, Entry>,
}

#[derive(Debug)]
pub(crate) struct Publication {
    pub index: Index,
    pub conflict: bool,
}

fn valid_key(key: &str, format: u32) -> bool {
    let Some((source, id)) = key.split_once('-') else { return false };
    let hash = id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit());
    match source {
        "trust" | "tasks" | "sessions" | "live" if format == 2 => hash || id == "unknown",
        "pending" if format == 2 => hash,
        "trust" | "tasks" => hash,
        _ => false,
    }
}

impl Index {
    pub fn read(storage: &Storage) -> Result<Option<Self>, ()> {
        let raw = match storage.key_path(KEY) {
            Some(path) => inser_core::backend::preview::launch::read_private(&path, LIMIT).map_err(|_| ())?,
            None => storage.try_get(KEY).map_err(|_| ())?,
        };
        let Some(raw) = raw else { return Ok(None) };
        let mut index: Self = serde_json::from_str(&raw).map_err(|_| ())?;
        if raw.len() as u64 > LIMIT || !matches!(index.format, 1 | 2) || index.sources.is_empty()
            || index.sources.iter().any(|(key, entry)| !valid_key(key, index.format) || entry.paths.iter().any(|p| !p.is_absolute()))
        {
            return Err(());
        }
        // La v1 mêlait archives, snapshot et créations. Conserver l'ensemble
        // sans le dupliquer sous la borne de taille. Les sessions durables sont
        // remplacées en dernier, après vérification et publication des trois.
        if index.format == 1 {
            index.sources = index.sources.into_iter().map(|(key, entry)| {
                (key.replacen("tasks-", "sessions-", 1), entry)
            }).collect();
            index.format = 2;
        }
        Ok(Some(index))
    }

    fn unchanged(&self, before: Option<&Self>, key: &str) -> bool {
        self.sources.get(key) == before.and_then(|old| old.sources.get(key))
    }

    pub fn contains(&self, key: &str, path: &std::path::Path) -> bool {
        self.sources.get(key).is_some_and(|entry| entry.paths.contains(path))
    }

    pub fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.sources.values().flat_map(|entry| &entry.paths)
    }

    pub fn writer(storage: Storage) -> Result<Writer, ()> {
        let guard = storage.guard(KEY).map_err(|_| ())?;
        Ok(Writer { storage, _guard: guard })
    }

    pub fn covers(&self, previous: &Self) -> bool {
        previous.sources.iter().all(|(key, old)| {
            if key.starts_with("pending-") {
                // Seule l'attribution du snapshot à une source live peut faire
                // disparaître le jeton entre les lectures de deux fenêtres.
                return match self.sources.get(key) {
                    Some(current) => current == old,
                    None => self.sources.iter().any(|(source, entry)| source.starts_with("live-")
                        && !self.unchanged(Some(previous), source) && old.paths.is_subset(&entry.paths)),
                };
            }
            self.sources.get(key).is_some_and(|current| {
                // Sans nouvelle révision, aucune racine ne peut avoir disparu.
                // Les sources anonymes, elles, ne peuvent que croître.
                current.revision >= old.revision
                    && ((current.revision > old.revision && !key.ends_with("-unknown")) || old.paths.is_subset(&current.paths))
            })
        })
    }
}

pub(crate) struct Writer {
    storage: Storage,
    _guard: Option<super::Guard>,
}

impl Writer {
    /// Sous le verrou, le disque doit encore couvrir le dernier inventaire connu.
    /// Seule la révision de la source au départ des RPC autorise un remplacement.
    /// Un jeton transfère les racines du seul abonnement qui a reçu le statut.
    pub fn publish(self, known: Option<&Index>, before: Option<&Index>, key: String,
        paths: BTreeSet<PathBuf>, replace: bool, pending: Option<&str>) -> Result<Publication, ()>
    {
        let storage = &self.storage;
        let mut current = match Index::read(storage)? {
            Some(index) if known.is_none_or(|old| index.covers(old)) => index,
            None if known.is_none() => Index { format: 2, sources: BTreeMap::new() },
            _ => return Err(()),
        };
        if !valid_key(&key, 2) || paths.iter().any(|p| !p.is_absolute()) {
            return Err(());
        }
        if let Some(token) = pending {
            let entry = current.sources.remove(token).ok_or(())?;
            if !token.starts_with("pending-") || !key.starts_with("live-") || !entry.paths.is_subset(&paths)
                || Some(&entry) != known.and_then(|old| old.sources.get(token))
            {
                return Err(());
            }
        }
        let previous = current.sources.get(&key);
        let replace = replace && !key.ends_with("-unknown") && !key.starts_with("pending-");
        // Même un ajout doit signaler une révision concurrente : le lecteur
        // ne doit pas prendre celle-ci comme point de départ de sa suppression.
        let conflict = !current.unchanged(before, &key);
        if pending.is_none() && let Some(entry) = previous {
            if replace && entry.paths == paths {
                return Ok(Publication { index: current, conflict: false });
            }
            if (!replace || conflict) && paths.is_subset(&entry.paths) {
                return Ok(Publication { index: current, conflict });
            }
        }
        let entry = current.sources.entry(key).or_default();
        if replace && !conflict {
            entry.paths = paths;
        } else {
            entry.paths.extend(paths);
        }
        // Les anciennes révisions aléatoires servent de point de départ à chaque source.
        entry.revision = entry.revision.checked_add(1).ok_or(())?;
        if serde_json::to_vec(&current).map_err(|_| ())?.len() as u64 > LIMIT {
            return Err(());
        }
        storage.set_private_durable(KEY, &current).map_err(|_| ())?;
        Ok(Publication { index: current, conflict })
    }
}

#[cfg(test)]
fn publish(storage: &Storage, before: Option<&Index>, key: String, paths: BTreeSet<PathBuf>, replace: bool) -> Result<Publication, ()> {
    Index::writer(storage.clone())?.publish(before, before, key, paths, replace, None)
}

#[test]
fn us79_moteur_p01_revisions_concurrentes_par_source() {
    let dir = tempfile::tempdir().unwrap();
    let a = Storage::dir(dir.path());
    let b = Storage::dir(dir.path());
    let trust = format!("trust-{}", "1".repeat(64));
    let tasks = format!("tasks-{}", "1".repeat(64));
    let before = publish(&a, None, trust.clone(), BTreeSet::new(), true).unwrap().index;
    let path = dir.path().to_path_buf();
    publish(&b, Some(&before), trust.clone(), [path.clone()].into(), false).unwrap();
    let stale = publish(&a, Some(&before), trust.clone(), BTreeSet::new(), true).unwrap();
    assert!(stale.conflict && stale.index.contains(&trust, &path));
    let other = path.join("copie");
    let union = publish(&a, Some(&before), trust.clone(), [other.clone()].into(), true).unwrap();
    assert!(union.conflict && union.index.contains(&trust, &path) && union.index.contains(&trust, &other));
    let same = publish(&b, Some(&before), trust.clone(), [path.clone(), other].into(), true).unwrap();
    assert!(!same.conflict);
    assert_eq!(union.index, same.index);
    let merged = publish(&a, Some(&before), tasks, BTreeSet::new(), true).unwrap().index;
    assert!(merged.contains(&trust, &path));
}

#[test]
fn us79_moteur_p04_migration_et_refus() {
    let dir = tempfile::tempdir().unwrap();
    let disk = Storage::dir(dir.path());
    let hash = "2".repeat(64);
    let tasks = format!("tasks-{hash}");
    let sessions = format!("sessions-{hash}");
    let original = serde_json::json!({"format":1,"sources":{tasks.clone():{"revision":7,"paths":["/archive"]}}});
    disk.set_private_durable(KEY, &original).unwrap();
    let before = Index::read(&disk).unwrap().unwrap();
    disk.set_failing(Some("refus"));
    assert!(publish(&disk, Some(&before), tasks.clone(), BTreeSet::new(), true).is_err());
    assert_eq!(disk.get_json(KEY), original);
    disk.set_failing(None);
    let saved = publish(&disk, Some(&before), tasks, BTreeSet::new(), true).unwrap().index;
    assert_eq!(disk.get_json(KEY)["format"], 2);
    assert!(saved.contains(&sessions, std::path::Path::new("/archive")));
    let done = publish(&disk, Some(&saved), sessions, BTreeSet::new(), true).unwrap().index;
    assert_eq!(done.paths().count(), 0);
    let key = "trust-unknown".to_string();
    let anon = publish(&disk, Some(&done), key.clone(), [dir.path().to_owned()].into(), false).unwrap().index;
    let kept = publish(&disk, Some(&anon), key.clone(), BTreeSet::new(), true).unwrap().index;
    assert!(kept.contains(&key, dir.path()));
}

#[test]
fn us79_moteur_p06_transfert_du_jeton_entre_fenetres() {
    let dir = tempfile::tempdir().unwrap();
    let disk = Storage::dir(dir.path());
    let token = format!("pending-{}", "3".repeat(64));
    let live = format!("live-{}", "4".repeat(64));
    let paths = BTreeSet::from([dir.path().to_path_buf()]);
    let before = publish(&disk, None, token.clone(), paths.clone(), false).unwrap().index;
    let known = Index::read(&disk).unwrap().unwrap();
    let mut missing = known.clone();
    missing.sources.remove(&token);
    assert!(!missing.covers(&known));
    let writer = Index::writer(disk.clone()).unwrap();
    let transferred = writer.publish(Some(&before), Some(&before), live, paths, false, Some(&token)).unwrap().index;
    assert!(!transferred.sources.contains_key(&token));
    assert!(transferred.covers(&known));
}
