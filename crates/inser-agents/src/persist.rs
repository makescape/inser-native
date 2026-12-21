//! Ce que l'original gardait dans `localStorage` (et IndexedDB) : des fichiers JSON sous
//! `<data_dir>/agents/`, un par clé (`inser.agents.screen` → `inser.agents.screen.json`).
//!
//! Toute valeur lue est revalidée par son module (`parse_*`), comme à la lecture de
//! `localStorage` : un fichier illisible ou absent vaut le défaut. Une écriture se fait en
//! entier (fichier temporaire puis renommage). Les tests utilisent [`Storage::memory`].

/// US34 : historiques Codex et Claude importés, archivés par profil.
pub mod imports;
pub(crate) mod preview;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{App, Global};
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::Value;

enum Backend {
    Dir(PathBuf),
    Memory(HashMap<String, String>),
}

/// Le stockage des préférences du mode Agents. Clonable : les clones partagent le même fond.
#[derive(Clone)]
pub struct Storage {
    backend: Arc<Mutex<Backend>>,
    /// Chaque écriture refusée avec ce message (tests du refus du stockage).
    failing: Arc<Mutex<Option<String>>>,
}

impl std::fmt::Debug for Storage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &*self.backend.lock() {
            Backend::Dir(dir) => write!(f, "Storage({})", dir.display()),
            Backend::Memory(_) => f.write_str("Storage(mémoire)"),
        }
    }
}

/// Le verrou d'une clé ([`Storage::guard`]), rendu à sa fin.
///
/// Fermer le fichier ne suffit pas : un enfant lancé par un autre fil (`posix_spawn` comme `fork`
/// puis `exec`) garde une copie du descripteur jusqu'à son `exec`, et le verrou `flock` suit cette
/// copie. Une fenêtre qui rend la main puis reprend aussitôt la clé se croyait alors refusée par un
/// autre écrivain. Le déverrouillage explicite libère la description partagée, copies comprises.
#[derive(Debug)]
pub(crate) struct Guard(std::fs::File);

impl Drop for Guard {
    fn drop(&mut self) {
        // Un échec ici n'a pas de recours : la fermeture qui suit libère le verrou au plus tard
        // quand la dernière copie se ferme, comme avant.
        let _ = self.0.unlock();
    }
}

/// Une clé devenue nom de fichier : lettres, chiffres, `.`, `-`, `_` ; le reste devient `_`.
fn file_name(key: &str) -> String {
    let safe: String = key
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect();
    format!("{safe}.json")
}

impl Storage {
    /// Des fichiers dans `dir` (créé à la première écriture).
    pub fn dir(dir: impl Into<PathBuf>) -> Self {
        Self { backend: Arc::new(Mutex::new(Backend::Dir(dir.into()))), failing: Arc::default() }
    }

    /// En mémoire : rien ne survit à la fenêtre (tests, exemples).
    pub fn memory() -> Self {
        Self { backend: Arc::new(Mutex::new(Backend::Memory(HashMap::new()))), failing: Arc::default() }
    }

    /// Le dossier de données de l'app (`inser_ui::core::paths()`), sous-dossier `agents`.
    pub fn default_for_app() -> Self {
        match inser_ui::core::paths().data_dir {
            Some(dir) => Self::dir(dir.join("agents")),
            None => Self::memory(),
        }
    }

    /// Refuse chaque écriture avec `message` (`None` : rétablit). Pour les tests.
    pub fn set_failing(&self, message: Option<&str>) {
        *self.failing.lock() = message.map(str::to_string);
    }

    /// Chemin de la clé pour les lectures qui imposent des contrôles de fichier supplémentaires.
    pub(crate) fn key_path(&self, key: &str) -> Option<PathBuf> {
        match &*self.backend.lock() {
            Backend::Dir(dir) => Some(dir.join(file_name(key))),
            Backend::Memory(_) => None,
        }
    }

    pub(crate) const PROJECTS_LIMIT: u64 = 8 * 1024 * 1024;

    /// Une liste tronquée ou filtrée ne peut ni autoriser un moteur, ni servir
    /// de base à une modification du catalogue par une autre fenêtre.
    pub(crate) fn projects(&self) -> Result<Option<Vec<String>>, ()> {
        use crate::catalog::{PROJECTS_KEY, valid_projects};
        let raw = match self.key_path(PROJECTS_KEY) {
            Some(path) => inser_core::backend::preview::launch::read_private(&path, Self::PROJECTS_LIMIT).map_err(|_| ())?,
            None => self.try_get(PROJECTS_KEY).map_err(|_| ())?,
        };
        let Some(raw) = raw else { return Ok(None) };
        let projects: Vec<String> = serde_json::from_str(&raw).map_err(|_| ())?;
        if !valid_projects(&projects) {
            return Err(());
        }
        Ok(Some(projects))
    }

    /// Le texte gardé sous `key`, s'il existe et se lit.
    pub fn get(&self, key: &str) -> Option<String> {
        self.try_get(key).ok().flatten()
    }

    /// Une lecture avant écriture doit distinguer une clé absente d’un fichier illisible.
    pub fn try_get(&self, key: &str) -> Result<Option<String>, String> {
        match &*self.backend.lock() {
            Backend::Dir(dir) => match std::fs::read_to_string(dir.join(file_name(key))) {
                Ok(value) => Ok(Some(value)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.to_string()),
            },
            Backend::Memory(map) => Ok(map.get(key).cloned()),
        }
    }

    /// Exclusion non bloquante entre processus. Le verrou est un fichier frère stable,
    /// car l'écriture remplace le JSON par renommage. En mémoire, GPUI sérialise les éditions.
    pub(crate) fn guard(&self, key: &str) -> Result<Option<Guard>, String> {
        let backend = self.backend.lock();
        let Backend::Dir(dir) = &*backend else { return Ok(None) };
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let path = dir.join(file_name(key)).with_extension("guard");
        let file = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true)
            .open(path).map_err(|e| e.to_string())?;
        file.try_lock().map_err(|e| e.to_string())?;
        Ok(Some(Guard(file)))
    }

    /// Une intention doit avoir atteint le disque avant d'appeler le moteur.
    /// L'appelant garde le verrou de cette clé depuis la relecture.
    pub(crate) fn set_durable<T: Serialize>(&self, key: &str, data: &T) -> Result<(), String> {
        self.write_durable(key, data, false)
    }

    pub(crate) fn set_private_durable<T: Serialize>(&self, key: &str, data: &T) -> Result<(), String> {
        self.write_durable(key, data, true)
    }

    fn write_durable<T: Serialize>(&self, key: &str, data: &T, private: bool) -> Result<(), String> {
        use std::io::Write;
        if let Some(message) = self.failing.lock().clone() {
            return Err(message);
        }
        let text = serde_json::to_string(data).map_err(|e| e.to_string())?;
        let mut backend = self.backend.lock();
        match &mut *backend {
            Backend::Memory(map) => {
                map.insert(key.to_string(), text);
                Ok(())
            }
            Backend::Dir(dir) => {
                std::fs::create_dir_all(&*dir).map_err(|e| e.to_string())?;
                let path = dir.join(file_name(key));
                let tmp = path.with_extension(format!("{}.tmp", rand::random::<u64>()));
                let mut options = std::fs::OpenOptions::new();
                if private {
                    // Restreindre le temporaire dès sa création, avant le premier octet.
                    #[cfg(unix)]
                    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
                }
                let mut out = options.create_new(true).write(true).open(&tmp).map_err(|e| e.to_string())?;
                let published = out.write_all(text.as_bytes()).and_then(|_| out.sync_all()).and_then(|_| {
                    drop(out);
                    std::fs::rename(&tmp, &path)
                });
                if let Err(e) = published {
                    let _ = std::fs::remove_file(tmp);
                    return Err(e.to_string());
                }
                #[cfg(unix)]
                std::fs::File::open(dir).and_then(|d| d.sync_all()).map_err(|e| e.to_string())?;
                Ok(())
            }
        }
    }

    /// Écrit `text` sous `key`, en entier.
    pub fn set(&self, key: &str, text: &str) -> Result<(), String> {
        if let Some(message) = self.failing.lock().clone() {
            return Err(message);
        }
        match &mut *self.backend.lock() {
            Backend::Dir(dir) => {
                std::fs::create_dir_all(&*dir).map_err(|e| e.to_string())?;
                let path = dir.join(file_name(key));
                let tmp = path.with_extension("json.tmp");
                std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
                std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
            }
            Backend::Memory(map) => {
                map.insert(key.to_string(), text.to_string());
                Ok(())
            }
        }
    }

    /// Oublie `key`.
    pub fn remove(&self, key: &str) -> Result<(), String> {
        if let Some(message) = self.failing.lock().clone() {
            return Err(message);
        }
        match &mut *self.backend.lock() {
            Backend::Dir(dir) => match std::fs::remove_file(dir.join(file_name(key))) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            },
            Backend::Memory(map) => {
                map.remove(key);
                Ok(())
            }
        }
    }

    /// La valeur JSON gardée sous `key` ; illisible ou absente : `Value::Null`
    /// (comme `JSON.parse(localStorage.getItem(key) ?? "null")`).
    pub fn get_json(&self, key: &str) -> Value {
        self.get(key).and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(Value::Null)
    }

    /// Écrit `value` en JSON sous `key`.
    pub fn set_json<T: Serialize + ?Sized>(&self, key: &str, value: &T) -> Result<(), String> {
        let text = serde_json::to_string(value).map_err(|e| e.to_string())?;
        self.set(key, &text)
    }
}

/// Le stockage en service, posé par [`crate::init`] (ou par un test).
pub struct StorageGlobal(pub Storage);

impl Global for StorageGlobal {}

/// Le stockage en service ; sans `init`, un stockage en mémoire neuf (rien n'est gardé).
pub fn storage(cx: &App) -> Storage {
    cx.try_global::<StorageGlobal>().map(|g| g.0.clone()).unwrap_or_else(Storage::memory)
}

/// Remplace le stockage en service (tests : `Storage::memory()`).
pub fn set_storage(cx: &mut App, storage: Storage) {
    cx.set_global(StorageGlobal(storage));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_round_trip_and_failing() {
        let s = Storage::memory();
        assert_eq!(s.get_json("k"), Value::Null);
        s.set_json("k", &serde_json::json!({"a": 1})).unwrap();
        assert_eq!(s.get_json("k")["a"], 1);
        s.set_failing(Some("disque plein"));
        assert_eq!(s.set("k", "1"), Err("disque plein".into()));
        s.set_failing(None);
        s.remove("k").unwrap();
        assert_eq!(s.get("k"), None);
    }

    #[test]
    fn dir_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::dir(dir.path().join("agents"));
        s.set_json("inser.agents.screen", &serde_json::json!({"view": "board"})).unwrap();
        assert!(dir.path().join("agents/inser.agents.screen.json").exists());
        assert_eq!(s.get_json("inser.agents.screen")["view"], "board");
        std::fs::write(dir.path().join("agents/bad.json"), "{").unwrap();
        assert_eq!(s.get_json("bad"), Value::Null);
        s.remove("inser.agents.screen").unwrap();
        s.remove("inser.agents.screen").unwrap();
    }

    /// Un enfant arrêté entre `fork` et `exec`, comme ceux que lancent les autres fils du processus
    /// (git, actions de projet, terminaux) : il garde une copie de chaque descripteur ouvert,
    /// verrous compris, jusqu'à son `exec`. Les descripteurs `O_CLOEXEC` ne se ferment qu'alors.
    #[cfg(unix)]
    struct ForkedChild {
        go: Option<std::io::PipeWriter>,
        spawner: Option<std::thread::JoinHandle<std::io::Result<std::process::ExitStatus>>>,
    }

    #[cfg(unix)]
    impl ForkedChild {
        /// Rend la main quand l'enfant est arrêté avant `exec`, ses copies ouvertes.
        fn hold() -> Self {
            use std::io::{Read as _, Write as _};
            use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
            use std::os::unix::process::CommandExt as _;
            let (mut ready_r, ready_w) = std::io::pipe().unwrap();
            let (go_r, go_w) = std::io::pipe().unwrap();
            let go_w_fd = go_w.as_raw_fd();
            let mut command = std::process::Command::new("/usr/bin/true");
            command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            // SAFETY : entre fork et exec, seulement close, write et read (sûrs pour les signaux).
            // L'enfant ferme sa copie de `go` : si le test s'arrête, il lit la fin et repart.
            unsafe {
                command.pre_exec(move || {
                    drop(OwnedFd::from_raw_fd(go_w_fd));
                    let _ = (&ready_w).write(&[1]);
                    let _ = (&go_r).read(&mut [0u8; 1]);
                    Ok(())
                });
            }
            let spawner = std::thread::spawn(move || command.status());
            ready_r.read_exact(&mut [0u8; 1]).expect("enfant arrêté avant exec");
            Self { go: Some(go_w), spawner: Some(spawner) }
        }

        /// Laisse l'enfant faire `exec` puis attend sa fin : ses copies sont alors fermées.
        fn release(mut self) {
            use std::io::Write as _;
            self.go.take().unwrap().write_all(&[1]).unwrap();
            let status = self.spawner.take().unwrap().join().unwrap().unwrap();
            assert!(status.success());
        }
    }

    #[cfg(unix)]
    impl Drop for ForkedChild {
        fn drop(&mut self) {
            drop(self.go.take());
            if let Some(spawner) = self.spawner.take() {
                let _ = spawner.join();
            }
        }
    }

    /// US50 · cause des refus « occupé » sous charge : une fenêtre rend le verrou puis le reprend
    /// pendant qu'un enfant lancé ailleurs tient encore une copie du descripteur. Le verrou rendu
    /// est libre aussitôt ; tant qu'il est tenu, l'autre fenêtre reste refusée.
    #[cfg(unix)]
    #[test]
    fn guard_rendu_est_libre_meme_si_un_enfant_garde_une_copie_du_descripteur() {
        let dir = tempfile::tempdir().unwrap();
        let first = Storage::dir(dir.path().join("agents"));
        let second = Storage::dir(dir.path().join("agents"));
        let held = first.guard("inser.cle").unwrap().expect("stockage durable");
        let child = ForkedChild::hold();
        assert!(second.guard("inser.cle").is_err(), "verrou tenu : l'autre fenêtre est refusée");
        drop(held);
        let retaken = second.guard("inser.cle");
        child.release();
        assert!(retaken.as_ref().is_ok_and(Option::is_some), "verrou rendu, copie héritée encore ouverte : {retaken:?}");
        drop(retaken);
        // L'enfant parti, rien ne reste tenu.
        assert!(first.guard("inser.cle").unwrap().is_some());
    }
}
