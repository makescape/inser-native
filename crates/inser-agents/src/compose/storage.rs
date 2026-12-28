//! Stockage local du compositeur (port de `compose/storage.ts`, lot 3) : brouillons et file
//! d'attente, gardés d'un lancement à l'autre. L'original utilisait IndexedDB ; ici un fichier
//! JSON par clé sous `<données>/agents/compose/<table>/` (pièces jointes comprises : jusqu'à
//! 64 Mio par message), et une version en mémoire pour les tests.
//!
//! L'API est synchrone : une écriture n'est tenue pour faite qu'une fois le fichier écrit et
//! renommé ; un message n'est envoyé qu'après. Une erreur est un message lisible.

use inser_core::i18n::tr;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{App, Global};
use parking_lot::Mutex;
use serde_json::Value;

/// Les tables : brouillons (par session, `new` pour le fil à venir), messages en file, suspensions de file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StoreName {
    Drafts,
    /// Intentions de repartir sans reprise, indépendantes de la file automatique.
    Fresh,
    /// La destination d’un premier message en copie, avant toute admission distante.
    Placements,
    /// La conversation importée que le premier message d’un brouillon poursuivra.
    Continuations,
    Queue,
    /// Même file et même JSON par clé. L'ancien lecteur ne descend pas dans les
    /// sous-dossiers de queue, même lorsqu'il réécrit tous ses messages.
    Corrections,
    Holds,
}

impl StoreName {
    pub const ALL: [StoreName; 7] = [Self::Drafts, Self::Fresh, Self::Placements, Self::Continuations, Self::Queue, Self::Corrections, Self::Holds];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Drafts => "drafts",
            Self::Fresh => "fresh",
            Self::Placements => "placements",
            Self::Continuations => "continuations",
            Self::Queue => "queue",
            Self::Corrections => "queue/corrections",
            Self::Holds => "holds",
        }
    }
}

enum Backend {
    Dir(PathBuf),
    Memory(BTreeMap<StoreName, BTreeMap<String, Value>>),
}

/// Une table relue : les paires lisibles, et ce qui ne l'est pas (clé, ou nom du fichier quand
/// la clé elle-même est illisible). Rien d'illisible n'est effacé : son module décide.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Table {
    pub entries: Vec<(String, Value)>,
    pub broken: Vec<String>,
}

/// Une table relue au mieux : ce qui a pu l'être, et les échecs momentanés (lecture d'un
/// fichier ou du dossier refusée, à retenter), distincts des formats invalides de `table.broken`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Partial {
    pub table: Table,
    /// `(clé, message)` ; clé `None` : l'énumération du dossier a échoué, l'entrée est inconnue.
    pub retry: Vec<(Option<String>, String)>,
}

impl Partial {
    /// Tout a été lu (les formats invalides compris, signalés à part).
    pub fn complete(&self) -> bool {
        self.retry.is_empty()
    }

    /// Le premier échec momentané, lisible.
    pub fn retry_error(&self) -> Option<String> {
        self.retry.first().map(|(key, e)| match key {
            Some(key) => format!("{key}: {e}"),
            None => e.clone(),
        })
    }
}

/// Une erreur de lecture d'un fichier : momentanée (à retenter) ou format invalide.
fn retryable(e: &std::io::Error) -> bool {
    !matches!(e.kind(), std::io::ErrorKind::InvalidData | std::io::ErrorKind::IsADirectory)
}

/// Un échec momentané simulé : table, clé (`None` : énumération), message.
type Transient = (StoreName, Option<String>, String);

/// Le stockage local du compositeur. Clonable : les clones partagent le même fond.
#[derive(Clone)]
pub struct LocalStore {
    backend: Arc<Mutex<Backend>>,
    /// Chaque écriture refusée avec ce message (tests du refus du stockage).
    failing: Arc<Mutex<Option<String>>>,
    /// Chaque effacement d'une table refusé avec ce message, les écritures passant (tests).
    failing_deletes: Arc<Mutex<Option<(StoreName, String)>>>,
    /// L'écriture d'une seule clé refusée : `(table, clé, message)` (tests).
    failing_put: Arc<Mutex<Option<(StoreName, String, String)>>>,
    /// Chaque lecture d'une table refusée avec ce message (tests : dossier illisible).
    failing_reads: Arc<Mutex<Option<String>>>,
    /// Écritures encore permises avant une coupure simulée (tests : arrêt entre deux écritures).
    budget: Arc<Mutex<Option<usize>>>,
    /// Entrées illisibles du fond en mémoire, par table (tests : fichier corrompu).
    corrupt: Arc<Mutex<Vec<(StoreName, String)>>>,
    /// Lectures momentanément refusées, par table : `(table, clé ou énumération, message)` (tests).
    transient: Arc<Mutex<Vec<Transient>>>,
    /// Les écritures faites, `(table, clé)`, dans l'ordre (tests).
    puts: Arc<Mutex<Vec<(StoreName, String)>>>,
}

impl std::fmt::Debug for LocalStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &*self.backend.lock() {
            Backend::Dir(dir) => write!(f, "LocalStore({})", dir.display()),
            Backend::Memory(_) => f.write_str("LocalStore(mémoire)"),
        }
    }
}

/// Une clé devenue nom de fichier sûr (hexadécimal de ses octets).
fn key_file(key: &str) -> String {
    let mut out = String::with_capacity(key.len() * 2 + 5);
    for b in key.bytes() {
        out.push_str(&format!("{b:02x}"));
    }
    out.push_str(".json");
    out
}

fn file_key(name: &str) -> Option<String> {
    let hex = name.strip_suffix(".json")?;
    // Hexadécimal ASCII seulement : un nom abîmé (caractère de remplacement, octets non UTF-8)
    // est signalé, jamais découpé au milieu d'un caractère.
    if hex.len() % 2 != 0 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok()).collect();
    String::from_utf8(bytes?).ok()
}

impl LocalStore {
    fn with(backend: Backend) -> Self {
        Self {
            backend: Arc::new(Mutex::new(backend)),
            failing: Arc::default(),
            failing_deletes: Arc::default(),
            failing_put: Arc::default(),
            failing_reads: Arc::default(),
            budget: Arc::default(),
            corrupt: Arc::default(),
            transient: Arc::default(),
            puts: Arc::default(),
        }
    }

    /// Des fichiers sous `dir` (une sous-dossier par table, créés à la première écriture).
    pub fn dir(dir: impl Into<PathBuf>) -> Self {
        Self::with(Backend::Dir(dir.into()))
    }

    /// En mémoire : rien ne survit à la fenêtre.
    pub fn memory() -> Self {
        Self::with(Backend::Memory(BTreeMap::new()))
    }

    /// Le dossier de données de l'app, sous-dossier `agents/compose`.
    pub fn default_for_app() -> Self {
        match inser_ui::core::paths().data_dir {
            Some(dir) => Self::dir(dir.join("agents").join("compose")),
            None => Self::memory(),
        }
    }

    /// Refuse chaque écriture avec `message` (`None` : rétablit).
    pub fn set_failing(&self, message: Option<&str>) {
        *self.failing.lock() = message.map(str::to_string);
    }

    /// Refuse chaque effacement dans `store` avec `message`, les écritures passant (`None` : rétablit).
    pub fn set_failing_deletes(&self, store: StoreName, message: Option<&str>) {
        *self.failing_deletes.lock() = message.map(|m| (store, m.to_string()));
    }

    /// Refuse l'écriture de `key` dans `store` avec `message`, les autres passant (`None` : rétablit).
    pub fn set_failing_put(&self, store: StoreName, key: &str, message: Option<&str>) {
        *self.failing_put.lock() = message.map(|m| (store, key.to_string(), m.to_string()));
    }

    /// Refuse chaque lecture de table avec `message` (`None` : rétablit).
    pub fn set_failing_reads(&self, message: Option<&str>) {
        *self.failing_reads.lock() = message.map(str::to_string);
    }

    /// Permet encore `writes` écritures ou effacements, puis refuse tout (`None` : sans limite).
    pub fn set_write_budget(&self, writes: Option<usize>) {
        *self.budget.lock() = writes;
    }

    /// Ajoute une entrée illisible sous `name` au fond en mémoire (tests).
    pub fn add_corrupt(&self, store: StoreName, name: &str) {
        self.corrupt.lock().push((store, name.to_string()));
    }

    /// Rend la lecture de `key` momentanément impossible avec `message` ; `key` `None` : une
    /// entrée du dossier ne peut être énumérée (tests). Voir [`Self::clear_transient`].
    pub fn add_transient(&self, store: StoreName, key: Option<&str>, message: &str) {
        self.transient.lock().push((store, key.map(str::to_string), message.to_string()));
    }

    /// Lève les échecs momentanés posés par [`Self::add_transient`].
    pub fn clear_transient(&self) {
        self.transient.lock().clear();
    }

    /// Le fichier de `key` (fond en fichiers seulement).
    pub fn file_of(&self, store: StoreName, key: &str) -> Option<PathBuf> {
        match &*self.backend.lock() {
            Backend::Dir(dir) => Some(dir.join(store.as_str()).join(key_file(key))),
            Backend::Memory(_) => None,
        }
    }

    /// Le dossier d'une table, à montrer pour une réparation à la main.
    pub fn location(&self, store: StoreName) -> Option<PathBuf> {
        match &*self.backend.lock() {
            Backend::Dir(dir) => Some(dir.join(store.as_str())),
            Backend::Memory(_) => None,
        }
    }

    /// Les écritures faites jusqu'ici, `(table, clé)` (tests).
    pub fn puts(&self) -> Vec<(StoreName, String)> {
        self.puts.lock().clone()
    }

    fn refuse(&self) -> Result<(), String> {
        if let Some(message) = self.failing.lock().clone() {
            return Err(message);
        }
        let mut budget = self.budget.lock();
        match budget.as_mut() {
            Some(0) => Err(tr("Writing was interrupted", "écriture interrompue").into()),
            Some(n) => {
                *n -= 1;
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// Toutes les paires lisibles d'une table (ordre des clés) ; l'illisible, momentané ou non,
    /// est passé (comportement d'origine, pour les lectures au mieux).
    pub fn all(&self, store: StoreName) -> Result<Vec<(String, Value)>, String> {
        self.read_partial(store).map(|p| p.table.entries)
    }

    /// Une table entière, lecture stricte : les paires lisibles (ordre des clés) et les formats
    /// invalides. Un échec momentané (dossier ou fichier qui ne peut être lu maintenant) est une
    /// erreur : rien n'est tenu pour absent, l'appelant retente plus tard.
    pub fn read(&self, store: StoreName) -> Result<Table, String> {
        let partial = self.read_partial(store)?;
        match partial.retry_error() {
            Some(e) => Err(e),
            None => Ok(partial.table),
        }
    }

    /// Une table relue au mieux : ce qui se lit, les formats invalides, et à part les échecs
    /// momentanés de fichiers ou d'entrées du dossier. Seul le dossier entier illisible est une
    /// erreur.
    pub fn read_partial(&self, store: StoreName) -> Result<Partial, String> {
        if let Some(message) = self.failing_reads.lock().clone() {
            return Err(message);
        }
        let mut partial = match &*self.backend.lock() {
            Backend::Memory(tables) => Partial {
                table: Table {
                    entries: tables.get(&store).map(|t| t.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default(),
                    broken: Vec::new(),
                },
                retry: Vec::new(),
            },
            Backend::Dir(dir) => {
                let folder = dir.join(store.as_str());
                let entries = match std::fs::read_dir(&folder) {
                    Ok(entries) => entries,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Partial::default()),
                    Err(e) => return Err(e.to_string()),
                };
                let mut partial = Partial::default();
                for entry in entries {
                    let entry = match entry {
                        Ok(entry) => entry,
                        // Une entrée qui ne s'énumère pas : sa clé est inconnue, la suite se lit.
                        Err(e) => {
                            partial.retry.push((None, e.to_string()));
                            continue;
                        }
                    };
                    let name = entry.file_name();
                    let name = name.to_string_lossy().to_string();
                    // Un fichier temporaire est une écriture jamais renommée : l'ancienne valeur tient.
                    if name.ends_with(".json.tmp") || !name.ends_with(".json") {
                        continue;
                    }
                    let Some(key) = file_key(&name) else {
                        partial.table.broken.push(name);
                        continue;
                    };
                    match std::fs::read(entry.path()) {
                        // Effacé entre l'énumération et la lecture : il n'est plus là.
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) if retryable(&e) => partial.retry.push((Some(key), e.to_string())),
                        Err(_) => partial.table.broken.push(key),
                        Ok(bytes) => match serde_json::from_slice(&bytes) {
                            Ok(value) => partial.table.entries.push((key, value)),
                            Err(_) => partial.table.broken.push(key),
                        },
                    }
                }
                partial.table.entries.sort_by(|a, b| a.0.cmp(&b.0));
                partial
            }
        };
        for (_, key, message) in self.transient.lock().iter().filter(|(s, _, _)| *s == store) {
            if let Some(key) = key {
                partial.table.entries.retain(|(k, _)| k != key);
            }
            partial.retry.push((key.clone(), message.clone()));
        }
        partial.table.broken.extend(self.corrupt.lock().iter().filter(|(s, _)| *s == store).map(|(_, k)| k.clone()));
        partial.table.broken.sort();
        Ok(partial)
    }

    /// Réserve une place vide pour un texte seul. Aucun ancien fichier de
    /// pièces ne doit accompagner ce texte après une relance. La publication
    /// échoue si un autre écrivain a déjà pris la clé, même entre deux fenêtres.
    pub(super) fn create_draft(&self, key: &str, related: &[String], value: &Value) -> Result<(), String> {
        let store = StoreName::Drafts;
        if let Some((_, _, message)) = self.failing_put.lock().clone().filter(|(s, k, _)| *s == store && k == key) {
            return Err(message);
        }
        self.refuse()?;
        let mut keys = std::iter::once(key).chain(related.iter().map(String::as_str));
        match &mut *self.backend.lock() {
            Backend::Memory(tables) => {
                let drafts = tables.entry(store).or_default();
                if keys.any(|k| drafts.contains_key(k) || self.corrupt.lock().iter().any(|(s, x)| *s == store && x == k)) {
                    return Err("draft slot occupied".into());
                }
                drafts.insert(key.to_owned(), value.clone());
            }
            Backend::Dir(dir) => {
                use std::fs::{OpenOptions, hard_link, remove_file, symlink_metadata};
                use std::io::{ErrorKind, Write};

                let table = dir.join(store.as_str());
                std::fs::create_dir_all(&table).map_err(|e| e.to_string())?;
                let path = table.join(key_file(key));
                let temp = path.with_extension(format!("{}.tmp", rand::random::<u64>()));
                let mut options = OpenOptions::new();
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
                let mut file = options.create_new(true).write(true).open(&temp).map_err(|e| e.to_string())?;
                let written = (|| -> std::io::Result<()> {
                    file.write_all(&serde_json::to_vec(value)?)?;
                    file.sync_all()?;
                    drop(file);
                    for item in keys {
                        match symlink_metadata(table.join(key_file(item))) {
                            Err(e) if e.kind() == ErrorKind::NotFound => {}
                            Err(e) => return Err(e),
                            Ok(_) => return Err(ErrorKind::AlreadyExists.into()),
                        }
                    }
                    // Contrairement à rename, le lien ne peut pas écraser la cible.
                    hard_link(&temp, &path)
                })();
                let _ = remove_file(temp);
                written.map_err(|e| e.to_string())?;
                #[cfg(unix)]
                std::fs::File::open(table).and_then(|d| d.sync_all()).map_err(|e| e.to_string())?;
            }
        }
        self.puts.lock().push((store, key.to_string()));
        Ok(())
    }

    /// Écrit `value` sous `key`.
    pub fn put(&self, store: StoreName, key: &str, value: &Value) -> Result<(), String> {
        if let Some((_, _, message)) = self.failing_put.lock().clone().filter(|(s, k, _)| *s == store && k == key) {
            return Err(message);
        }
        self.refuse()?;
        match &mut *self.backend.lock() {
            Backend::Memory(tables) => {
                tables.entry(store).or_default().insert(key.to_string(), value.clone());
            }
            Backend::Dir(dir) => {
                let table = dir.join(store.as_str());
                std::fs::create_dir_all(&table).map_err(|e| e.to_string())?;
                let path = table.join(key_file(key));
                let tmp = path.with_extension("json.tmp");
                let text = serde_json::to_string(value).map_err(|e| e.to_string())?;
                // Écrit jusqu'au disque avant le renommage : une coupure laisse l'ancienne valeur
                // ou la nouvelle, jamais un fichier vide sous le bon nom.
                let written = (|| {
                    use std::io::Write;
                    let mut file = std::fs::File::create(&tmp)?;
                    file.write_all(text.as_bytes())?;
                    file.sync_all()
                })();
                if let Err(e) = written {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(e.to_string());
                }
                std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
            }
        }
        self.corrupt.lock().retain(|(s, k)| !(*s == store && k == key));
        self.puts.lock().push((store, key.to_string()));
        Ok(())
    }

    /// Retire `key` (absente : rien).
    pub fn delete(&self, store: StoreName, key: &str) -> Result<(), String> {
        if let Some((_, message)) = self.failing_deletes.lock().clone().filter(|(s, _)| *s == store) {
            return Err(message);
        }
        self.refuse()?;
        self.corrupt.lock().retain(|(s, k)| !(*s == store && k == key));
        match &mut *self.backend.lock() {
            Backend::Memory(tables) => {
                if let Some(t) = tables.get_mut(&store) {
                    t.remove(key);
                }
                Ok(())
            }
            Backend::Dir(dir) => match std::fs::remove_file(dir.join(store.as_str()).join(key_file(key))) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            },
        }
    }

    /// Le nombre de clés d'une table (tests).
    pub fn len(&self, store: StoreName) -> usize {
        self.all(store).map(|v| v.len()).unwrap_or(0)
    }

    pub fn has(&self, store: StoreName, key: &str) -> bool {
        self.all(store).is_ok_and(|v| v.iter().any(|(k, _)| k == key))
    }
}

struct LocalStoreGlobal(LocalStore);
impl Global for LocalStoreGlobal {}

/// Le stockage en service ; sans `set_local_store` ni `init`, un stockage en mémoire posé à la
/// première demande (rien ne survit au redémarrage).
pub fn local_store(cx: &mut App) -> LocalStore {
    if let Some(g) = cx.try_global::<LocalStoreGlobal>() {
        return g.0.clone();
    }
    let store = LocalStore::memory();
    cx.set_global(LocalStoreGlobal(store.clone()));
    store
}

/// Remplace le stockage (tests : `LocalStore::memory()`).
pub fn set_local_store(cx: &mut App, store: LocalStore) {
    cx.set_global(LocalStoreGlobal(store));
}

/// Pose le stockage de l'app (fichiers sous le dossier de données), sauf s'il l'est déjà.
pub fn init(cx: &mut App) {
    if cx.try_global::<LocalStoreGlobal>().is_none() {
        cx.set_global(LocalStoreGlobal(LocalStore::default_for_app()));
    }
}

/// Message lisible d'une écriture refusée.
pub fn storage_error(e: &str) -> String {
    if e.is_empty() { tr("Local storage unavailable", "stockage local indisponible").into() } else { e.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn memory_tables_and_failing() {
        let s = LocalStore::memory();
        s.put(StoreName::Drafts, "new", &json!({"text": "a"})).unwrap();
        assert_eq!(s.all(StoreName::Drafts).unwrap(), vec![("new".to_string(), json!({"text": "a"}))]);
        s.set_failing(Some("quota dépassé"));
        assert_eq!(s.put(StoreName::Drafts, "x", &json!(1)), Err("quota dépassé".into()));
        assert_eq!(s.delete(StoreName::Drafts, "new"), Err("quota dépassé".into()));
        s.set_failing(None);
        s.delete(StoreName::Drafts, "new").unwrap();
        assert_eq!(s.len(StoreName::Drafts), 0);
        assert_eq!(storage_error(""), "Local storage unavailable");
    }

    #[test]
    fn dev_ins_245_deux_ecrivains_sur_la_meme_place_ne_publient_qu_un_texte() {
        let dir = tempfile::tempdir().unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let workers = ["ABRICOT", "ANANAS"].map(|text| {
            let barrier = barrier.clone();
            let disk = LocalStore::dir(dir.path());
            std::thread::spawn(move || {
                let value = json!({"text": text, "files":[]});
                barrier.wait();
                disk.create_draft("new", &["new#fichiers".into(), "new#extraits".into()], &value).ok().map(|()| value)
            })
        });
        let saved: Vec<_> = workers.into_iter().filter_map(|t| t.join().unwrap()).collect();
        assert_eq!(saved.len(), 1);
        let disk = LocalStore::dir(dir.path());
        assert_eq!(disk.all(StoreName::Drafts).unwrap(), vec![("new".to_owned(), saved[0].clone())]);
        assert_eq!(std::fs::read_dir(disk.location(StoreName::Drafts).unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn files_one_per_key() {
        let dir = tempfile::tempdir().unwrap();
        let s = LocalStore::dir(dir.path());
        s.put(StoreName::Queue, "msg-1#x/y", &json!({"id": "msg-1"})).unwrap();
        s.put(StoreName::Holds, "desk-abc", &json!("stopped")).unwrap();
        assert_eq!(s.all(StoreName::Queue).unwrap(), vec![("msg-1#x/y".to_string(), json!({"id": "msg-1"}))]);
        assert!(s.has(StoreName::Holds, "desk-abc"));
        s.delete(StoreName::Queue, "msg-1#x/y").unwrap();
        s.delete(StoreName::Queue, "absent").unwrap();
        assert!(s.all(StoreName::Queue).unwrap().is_empty());
        assert!(LocalStore::dir(dir.path().join("nothing")).all(StoreName::Drafts).unwrap().is_empty());
    }

    // Un fichier corrompu n'est ni passé en silence ni effacé ; un temporaire jamais renommé est ignoré.
    #[test]
    fn unreadable_files_are_reported_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let s = LocalStore::dir(dir.path());
        s.put(StoreName::Holds, "desk-a", &json!("stopped")).unwrap();
        s.put(StoreName::Holds, "desk-b", &json!("failed")).unwrap();
        let a = s.file_of(StoreName::Holds, "desk-a").unwrap();
        std::fs::write(&a, "{\"stop").unwrap();
        std::fs::write(a.with_extension("json.tmp"), "\"failed\"").unwrap();
        std::fs::write(dir.path().join("holds").join("zz.json"), "\"stopped\"").unwrap();
        let t = s.read(StoreName::Holds).unwrap();
        assert_eq!(t.entries, vec![("desk-b".to_string(), json!("failed"))]);
        assert_eq!(t.broken, vec!["desk-a".to_string(), "zz.json".to_string()]);
        assert!(a.exists());
        assert_eq!(s.all(StoreName::Holds).unwrap().len(), 1);
        // Réécrire la clé répare le fichier.
        s.put(StoreName::Holds, "desk-a", &json!("failed")).unwrap();
        assert_eq!(s.read(StoreName::Holds).unwrap().broken, vec!["zz.json".to_string()]);
    }

    // Un nom de fichier abîmé (non ASCII, non hexadécimal) est rendu illisible, sans panique.
    #[test]
    fn malformed_names_are_reported_not_sliced() {
        assert_eq!(file_key("\u{fffd}a.json"), None);
        assert_eq!(file_key("é0.json"), None);
        assert_eq!(file_key("+1.json"), None);
        assert_eq!(file_key("zz.json"), None);
        assert_eq!(file_key(&key_file("msg-1#x/y")), Some("msg-1#x/y".to_string()));
        let dir = tempfile::tempdir().unwrap();
        let s = LocalStore::dir(dir.path());
        s.put(StoreName::Queue, "ok", &json!(1)).unwrap();
        let table = dir.path().join("queue");
        std::fs::write(table.join("\u{fffd}a.json"), "1").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            // Octet non UTF-8 : `to_string_lossy` en fait « �a », de longueur paire.
            let _ = std::fs::write(table.join(std::ffi::OsStr::from_bytes(b"\xffa.json")), "1");
        }
        let t = s.read(StoreName::Queue).unwrap();
        assert_eq!(t.entries, vec![("ok".to_string(), json!(1))]);
        assert!(!t.broken.is_empty());
        assert!(t.broken.iter().all(|n| n.ends_with(".json")));
        assert!(table.join("\u{fffd}a.json").exists(), "gardé pour une réparation");
    }

    // Un fichier complet mais illisible reste en place et signalé, même après d'autres écritures.
    #[test]
    fn complete_but_unreadable_file_stays_for_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let s = LocalStore::dir(dir.path());
        s.put(StoreName::Queue, "msg-a", &json!({"id": "msg-a"})).unwrap();
        let file = s.file_of(StoreName::Queue, "msg-a").unwrap();
        std::fs::write(&file, b"\xff\xfe pas du json").unwrap();
        s.put(StoreName::Queue, "msg-b", &json!({"id": "msg-b"})).unwrap();
        let t = s.read(StoreName::Queue).unwrap();
        assert_eq!(t.broken, vec!["msg-a".to_string()]);
        assert_eq!(std::fs::read(&file).unwrap(), b"\xff\xfe pas du json");
    }

    // Un fichier qui ne peut être lu maintenant (droits) n'est pas un format invalide : la lecture
    // stricte échoue et se retente, la lecture au mieux garde le reste ; rétabli, tout se relit.
    #[cfg(unix)]
    #[test]
    fn transient_file_read_is_retried_not_reported_broken() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let s = LocalStore::dir(dir.path());
        s.put(StoreName::Queue, "msg-a", &json!({"id": "msg-a"})).unwrap();
        s.put(StoreName::Queue, "msg-b", &json!({"id": "msg-b"})).unwrap();
        let file = s.file_of(StoreName::Queue, "msg-a").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&file).is_ok() {
            // Superutilisateur : les droits ne bloquent rien, le cas ne se simule pas ici.
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
            return;
        }
        let e = s.read(StoreName::Queue).unwrap_err();
        assert!(e.starts_with("msg-a: "), "{e}");
        let p = s.read_partial(StoreName::Queue).unwrap();
        assert!(!p.complete());
        assert_eq!(p.table.entries, vec![("msg-b".to_string(), json!({"id": "msg-b"}))]);
        assert!(p.table.broken.is_empty(), "momentané, pas illisible");
        assert_eq!(s.all(StoreName::Queue).unwrap().len(), 1, "lecture au mieux d'origine");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let t = s.read(StoreName::Queue).unwrap();
        assert_eq!(t.entries.len(), 2);
        assert!(t.broken.is_empty());
    }

    // Un dossier au nom d'une entrée ne se lira jamais : format invalide, signalé et gardé.
    #[test]
    fn directory_named_like_an_entry_is_broken() {
        let dir = tempfile::tempdir().unwrap();
        let s = LocalStore::dir(dir.path());
        s.put(StoreName::Holds, "desk-a", &json!("stopped")).unwrap();
        std::fs::create_dir(dir.path().join("holds").join(key_file("desk-b"))).unwrap();
        let t = s.read(StoreName::Holds).unwrap();
        assert_eq!(t.entries, vec![("desk-a".to_string(), json!("stopped"))]);
        assert_eq!(t.broken, vec!["desk-b".to_string()]);
    }

    // Échecs momentanés simulés : clé connue ou entrée du dossier inconnue. La lecture stricte
    // échoue sans rien tenir pour absent ; la lecture au mieux rend le reste ; levés, tout revient.
    #[test]
    fn simulated_transient_reads_split_strict_and_partial() {
        let s = LocalStore::memory();
        s.put(StoreName::Drafts, "a", &json!(1)).unwrap();
        s.put(StoreName::Drafts, "b", &json!(2)).unwrap();
        s.add_transient(StoreName::Drafts, Some("b"), "occupé");
        assert_eq!(s.read(StoreName::Drafts), Err("b: occupé".into()));
        let p = s.read_partial(StoreName::Drafts).unwrap();
        assert_eq!(p.table.entries, vec![("a".to_string(), json!(1))]);
        assert_eq!(p.retry, vec![(Some("b".to_string()), "occupé".to_string())]);
        assert_eq!(s.all(StoreName::Drafts).unwrap().len(), 1);
        assert!(s.read(StoreName::Queue).is_ok(), "une autre table n'est pas touchée");
        s.clear_transient();
        s.add_transient(StoreName::Drafts, None, "entrée illisible");
        assert_eq!(s.read(StoreName::Drafts), Err("entrée illisible".into()));
        assert_eq!(s.all(StoreName::Drafts).unwrap().len(), 2, "rien de lisible n'est perdu");
        s.clear_transient();
        assert_eq!(s.read(StoreName::Drafts).unwrap().entries.len(), 2);
    }

    // Les refus simulés : effacements seuls, puis coupure après un nombre d'écritures.
    #[test]
    fn simulated_delete_failure_and_write_budget() {
        let s = LocalStore::memory();
        s.put(StoreName::Queue, "a", &json!(1)).unwrap();
        s.set_failing_deletes(StoreName::Queue, Some("lecture seule"));
        assert_eq!(s.delete(StoreName::Queue, "a"), Err("lecture seule".into()));
        s.delete(StoreName::Drafts, "a").unwrap();
        s.put(StoreName::Queue, "b", &json!(2)).unwrap();
        s.set_failing_deletes(StoreName::Queue, None);
        s.set_write_budget(Some(1));
        s.put(StoreName::Queue, "c", &json!(3)).unwrap();
        assert!(s.delete(StoreName::Queue, "a").is_err());
        s.set_write_budget(None);
        assert_eq!(s.len(StoreName::Queue), 3);
        s.add_corrupt(StoreName::Holds, "desk-x");
        assert_eq!(s.read(StoreName::Holds).unwrap().broken, vec!["desk-x".to_string()]);
        s.delete(StoreName::Holds, "desk-x").unwrap();
        assert!(s.read(StoreName::Holds).unwrap().broken.is_empty());
    }
}
