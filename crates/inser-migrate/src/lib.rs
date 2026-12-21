//! Reprise, une seule fois, des données que l'app Tauri gardait dans sa webview.
//!
//! L'original rangeait ses préférences d'interface dans le `localStorage` de WebView2
//! (`%LOCALAPPDATA%\dev.inser.app\EBWebView\Default\Local Storage\leveldb`) : apparence,
//! catalogue et projets du mode Agents, écran, préférences d'usage, défauts de tâche, modèles
//! masqués. L'app native les garde en fichiers JSON (`<data_dir>/appearance.json`,
//! `<data_dir>/agents/<clé>.json`). Au premier lancement natif, [`import_tauri_data`] les recopie.
//!
//! Règles : la base de la webview n'est jamais ouverte en place (copie dans un dossier
//! temporaire, ouverte là, puis effacée) ; un fichier natif existant n'est jamais remplacé ;
//! un repère (`<data_dir>/tauri-import.json`) empêche toute seconde reprise.
//!
//! Brouillons et file d'attente du compositeur (IndexedDB `inser.compose`) ne sont pas repris :
//! leurs valeurs sont sérialisées par V8 (enveloppe Blink, pièces jointes possibles en blobs
//! externes) et leurs clés suivent le codage propre à IndexedDB (comparateur `idb_cmp1`) ;
//! rien ne permet de les relire de façon sûre ici. Le rapport le signale.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_core::Paths;
use rusty_leveldb::{DB, LdbIterator, Options};
use serde_json::Value;

/// Nom du repère écrit dans le dossier de données une fois la reprise faite.
pub const MARKER: &str = "tauri-import.json";

/// Les autres clés `inser.*` sans équivalent natif, gardées telles quelles pour plus tard.
pub const ARCHIVE: &str = "tauri-local-storage.json";

/// Origines de la webview, de la plus probable à la moins probable : l'app livrée
/// (`http://tauri.localhost` sous Windows), puis celle du développement (`localhost:1430`).
const ORIGINS: &[&str] = &[
    "http://tauri.localhost",
    "https://tauri.localhost",
    "tauri://localhost",
    "http://localhost:1430",
];

/// Clés de l'original propres au développement (harness simulé) : jamais reprises.
fn is_dev_only(key: &str) -> bool {
    key == "inser.harness" || key.starts_with("inser.mock.")
}

/// Où va une clé de `localStorage` dans l'app native (chemin relatif au dossier de données).
/// `None` : pas d'équivalent natif (la clé part dans [`ARCHIVE`]).
pub fn target_of(key: &str) -> Option<PathBuf> {
    match key {
        "inser.appearance" => Some(PathBuf::from("appearance.json")),
        // `inser-agents/src/persist.rs` : un fichier par clé, `<clé>.json`, sous `agents/`.
        "inser.agents.catalog"
        | "inser.agents.projects"
        | "inser.agents.screen"
        | "inser.agents.usagePage"
        | "inser.agents.taskDefaults"
        | "inser.agents.hiddenModels" => Some(Path::new("agents").join(format!("{key}.json"))),
        _ => None,
    }
}

/// Une entrée de `localStorage` décodée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub origin: String,
    pub key: String,
    pub value: String,
}

/// Une chaîne de `localStorage` : un octet de format, puis le texte (`0` : UTF-16LE,
/// `1` : Latin-1). `None` : format inconnu ou UTF-16 de longueur impaire.
pub fn decode_string(bytes: &[u8]) -> Option<String> {
    let (&format, rest) = bytes.split_first()?;
    match format {
        0 => {
            if rest.len() % 2 != 0 {
                return None;
            }
            let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            Some(String::from_utf16_lossy(&units))
        }
        1 => Some(rest.iter().map(|&b| char::from(b)).collect()),
        _ => None,
    }
}

/// Une paire de la base `localStorage` de Chromium : clé `_<origine>\0<chaîne>`, valeur
/// `<chaîne>` (cf. [`decode_string`]). Les autres lignes (`VERSION`, `META:…`,
/// `METAACCESS:…`) rendent `None`.
pub fn decode_entry(key: &[u8], value: &[u8]) -> Option<Entry> {
    let rest = key.strip_prefix(b"_")?;
    let sep = rest.iter().position(|&b| b == 0)?;
    let origin = std::str::from_utf8(&rest[..sep]).ok()?.to_owned();
    Some(Entry { origin, key: decode_string(&rest[sep + 1..])?, value: decode_string(value)? })
}

/// Rang d'une origine : celles de [`ORIGINS`] dans l'ordre, les autres après.
fn origin_rank(origin: &str) -> usize {
    ORIGINS.iter().position(|o| *o == origin).unwrap_or(ORIGINS.len())
}

/// Pour chaque clé, la valeur de l'origine la mieux placée.
pub fn pick(entries: Vec<Entry>) -> BTreeMap<String, Entry> {
    let mut chosen: BTreeMap<String, Entry> = BTreeMap::new();
    for entry in entries {
        let better = chosen.get(&entry.key).is_none_or(|old| origin_rank(&entry.origin) < origin_rank(&old.origin));
        if better {
            chosen.insert(entry.key.clone(), entry);
        }
    }
    chosen
}

/// Ce que la reprise a fait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Déjà faite (repère présent) : rien n'a été lu.
    AlreadyDone,
    /// Pas de dossier de données : rien à faire.
    NoDataDir,
    /// Pas de données de l'app Tauri sur cette machine.
    NoSource,
    /// Reprise faite (même partiellement : voir `notes`).
    Done,
    /// La base n'a pas pu être lue ; le repère est posé quand même (rien n'est retenté).
    Failed(String),
}

/// Le compte rendu de [`import_tauri_data`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub status: Status,
    /// Le dossier `localStorage` lu (l'original, jamais modifié).
    pub source: Option<PathBuf>,
    /// Les clés reprises et le fichier écrit pour chacune.
    pub imported: Vec<(String, PathBuf)>,
    /// Les clés laissées de côté parce que le fichier natif existait déjà.
    pub kept: Vec<String>,
    /// Remarques lisibles (valeurs invalides, IndexedDB non reprise…).
    pub notes: Vec<String>,
}

impl Report {
    fn new(status: Status) -> Self {
        Self { status, source: None, imported: Vec::new(), kept: Vec::new(), notes: Vec::new() }
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.status {
            Status::AlreadyDone => return f.write_str(tr("Tauri data already imported", "reprise des données Tauri déjà faite")),
            Status::NoDataDir => return f.write_str(tr("No data directory. Import skipped.", "pas de dossier de données : reprise ignorée")),
            Status::NoSource => return f.write_str(tr("No Tauri data to import", "aucune donnée de l'app Tauri à reprendre")),
            Status::Failed(e) => write!(f, "{}", tr_format!("Could not import Tauri data: {e}", "reprise des données Tauri impossible : {e}"))?,
            Status::Done => {
                let keys: Vec<&str> = self.imported.iter().map(|(k, _)| k.as_str()).collect();
                write!(f, "{}", tr_format!("Imported Tauri data: {}", "données Tauri reprises : {}", if keys.is_empty() { tr("none", "aucune").into() } else { keys.join(", ") }))?;
                if !self.kept.is_empty() {
                    write!(f, "{}", tr_format!(". Kept existing data: {}", " ; déjà présentes, gardées : {}", self.kept.join(", ")))?;
                }
            }
        }
        for note in &self.notes {
            write!(f, "\n  {note}")?;
        }
        Ok(())
    }
}

/// Le dossier `Default` de la webview de l'app Tauri.
pub fn webview_dir(paths: &Paths) -> Option<PathBuf> {
    paths.local_data_dir.as_ref().map(|d| d.join("EBWebView").join("Default"))
}

/// Reprend une fois les données de l'app Tauri. À appeler au lancement, avant
/// `inser_ui::appearance::init` et `inser_agents::init` (qui lisent les fichiers écrits ici).
/// Ne panique pas ; une erreur finit dans le rapport.
pub fn import_tauri_data(paths: &Paths) -> Report {
    let Some(data_dir) = paths.data_dir.as_deref() else {
        return Report::new(Status::NoDataDir);
    };
    match webview_dir(paths) {
        Some(webview) => import_from(&webview, data_dir, &std::env::temp_dir()),
        None => Report::new(Status::NoSource),
    }
}

/// La reprise depuis le dossier `webview` (son `Local Storage\leveldb`) vers `data_dir` ;
/// la copie de travail va sous `tmp`.
pub fn import_from(webview: &Path, data_dir: &Path, tmp: &Path) -> Report {
    let marker = data_dir.join(MARKER);
    if marker.exists() {
        return Report::new(Status::AlreadyDone);
    }
    let source = webview.join("Local Storage").join("leveldb");
    if !source.join("CURRENT").is_file() {
        return Report::new(Status::NoSource);
    }
    let mut report = Report::new(Status::Done);
    report.source = Some(source.clone());
    match read_local_storage(&source, tmp) {
        Ok(entries) => write_entries(pick(entries), data_dir, &mut report),
        Err(e) => report.status = Status::Failed(e),
    }
    if has_compose_db(webview) {
        report.notes.push(
            tr(
                "Composer drafts and queue (IndexedDB “inser.compose”) were not imported. V8 data cannot be safely read outside the webview.",
                "brouillons et file d'attente du compositeur (IndexedDB « inser.compose ») non repris : \
             valeurs sérialisées par V8, illisibles de façon sûre hors de la webview",
            )
                .into(),
        );
    }
    if let Err(e) = write_marker(&marker, &report) {
        report.notes.push(tr_format!("Could not write marker {}: {e}", "repère {} non écrit : {e}", marker.display()));
    }
    report
}

/// Une base IndexedDB de la webview (le compositeur en avait une).
fn has_compose_db(webview: &Path) -> bool {
    std::fs::read_dir(webview.join("IndexedDB")).is_ok_and(|dir| {
        dir.flatten().any(|e| e.file_name().to_string_lossy().ends_with(".indexeddb.leveldb"))
    })
}

/// Toutes les entrées de la base `localStorage` dans `source`, lue sur une copie.
pub fn read_local_storage(source: &Path, tmp: &Path) -> Result<Vec<Entry>, String> {
    let copy = tmp.join(format!(
        "inser-tauri-import-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
    ));
    let result = copy_dir(source, &copy).and_then(|()| read_db(&copy));
    let _ = std::fs::remove_dir_all(&copy);
    result
}

/// Copie les fichiers de `from` dans `to` (sans `LOCK`, propre au processus qui la tient).
fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{} : {e}", to.display()))?;
    let dir = std::fs::read_dir(from).map_err(|e| format!("{} : {e}", from.display()))?;
    for entry in dir.flatten() {
        let name = entry.file_name();
        if name == "LOCK" || !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        std::fs::copy(entry.path(), to.join(&name)).map_err(|e| format!("{} : {e}", entry.path().display()))?;
    }
    Ok(())
}

fn read_db(dir: &Path) -> Result<Vec<Entry>, String> {
    let options = Options { create_if_missing: false, ..Options::default() };
    let mut db = DB::open(dir, options).map_err(|e| tr_format!("Could not read localStorage database: {e}", "base localStorage illisible : {e}"))?;
    let mut iter = db.new_iter().map_err(|e| tr_format!("Could not read localStorage database: {e}", "base localStorage illisible : {e}"))?;
    let mut entries = Vec::new();
    while let Some((key, value)) = iter.next() {
        if let Some(entry) = decode_entry(&key, &value) {
            entries.push(entry);
        }
    }
    Ok(entries)
}

/// Écrit les clés reprises (sans jamais remplacer un fichier) et archive les autres.
fn write_entries(chosen: BTreeMap<String, Entry>, data_dir: &Path, report: &mut Report) {
    let mut archive = serde_json::Map::new();
    for (key, entry) in chosen {
        if !key.starts_with("inser.") || is_dev_only(&key) {
            continue;
        }
        let Some(target) = target_of(&key) else {
            archive.insert(key, Value::String(entry.value));
            continue;
        };
        if serde_json::from_str::<Value>(&entry.value).is_err() {
            report.notes.push(tr_format!("{key}: skipped a non-JSON value", "{key} : valeur qui n'est pas du JSON, ignorée"));
            continue;
        }
        let path = data_dir.join(target);
        if path.exists() {
            report.kept.push(key);
            continue;
        }
        match write_new(&path, &entry.value) {
            Ok(()) => report.imported.push((key, path)),
            Err(e) => report.notes.push(tr_format!("{key}: could not write {} ({e})", "{key} : {} non écrit ({e})", path.display())),
        }
    }
    if !archive.is_empty() {
        let path = data_dir.join(ARCHIVE);
        let keys: Vec<String> = archive.keys().cloned().collect();
        let text = serde_json::to_string_pretty(&Value::Object(archive)).unwrap_or_default();
        if path.exists() {
            report.notes.push(tr_format!("{} already exists. Skipped archiving {}.", "{} existe déjà : {} non archivées", path.display(), keys.join(", ")));
        } else if let Err(e) = write_new(&path, &text) {
            report.notes.push(tr_format!("Could not write {} ({e})", "{} non écrit ({e})", path.display()));
        } else {
            report.notes.push(tr_format!("No native equivalent. Preserved in {}: {}", "sans équivalent natif, gardées dans {} : {}",
                path.display(),
                keys.join(", ")
            ));
        }
    }
}

/// Écrit `text` dans `path`, qui ne doit pas exister (fichier temporaire puis renommage).
fn write_new(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.import");
    std::fs::write(&tmp, text)?;
    if path.exists() {
        let _ = std::fs::remove_file(&tmp);
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, tr("File created during import", "fichier apparu entre-temps")));
    }
    std::fs::rename(&tmp, path)
}

fn write_marker(marker: &Path, report: &Report) -> std::io::Result<()> {
    // Statut persistant du marqueur historique, indépendant de la langue de l'interface.
    let status = match &report.status {
        Status::Failed(e) => format!("échec : {e}"),
        _ => "faite".into(),
    };
    let body = serde_json::json!({
        "status": status,
        "source": report.source.as_ref().map(|p| p.display().to_string()),
        "imported": report.imported.iter().map(|(k, _)| k).collect::<Vec<_>>(),
        "kept": report.kept,
        "notes": report.notes,
        "at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
    });
    if let Some(dir) = marker.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(marker, serde_json::to_string_pretty(&body).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Une clé de `localStorage` telle que Chromium l'écrit (nom en Latin-1).
    fn ls_key(origin: &str, key: &str) -> Vec<u8> {
        let mut out = format!("_{origin}").into_bytes();
        out.extend([0, 1]);
        out.extend(key.bytes());
        out
    }

    fn latin1(text: &str) -> Vec<u8> {
        let mut out = vec![1];
        out.extend(text.chars().map(|c| c as u8));
        out
    }

    fn utf16(text: &str) -> Vec<u8> {
        let mut out = vec![0];
        out.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        out
    }

    #[test]
    fn strings_decode_in_both_formats() {
        assert_eq!(decode_string(b"\x01{\"a\":1}").as_deref(), Some("{\"a\":1}"));
        // Latin-1 : un octet par caractère, `é` = 0xE9.
        assert_eq!(decode_string(&[1, b'c', 0xE9]).as_deref(), Some("cé"));
        assert_eq!(decode_string(&utf16("« Réglages » ✓")).as_deref(), Some("« Réglages » ✓"));
        assert_eq!(decode_string(&[0, 0x41]), None, "UTF-16 de longueur impaire");
        assert_eq!(decode_string(&[7, b'x']), None, "format inconnu");
        assert_eq!(decode_string(&[]), None);
    }

    #[test]
    fn entries_decode_and_metadata_is_skipped() {
        // Octets relevés dans une vraie base (WebView2, app en développement).
        let key = b"_http://localhost:1430\x00\x01inser.mode";
        assert_eq!(
            decode_entry(key, b"\x01agents"),
            Some(Entry { origin: "http://localhost:1430".into(), key: "inser.mode".into(), value: "agents".into() })
        );
        let mut utf16_key = b"_http://tauri.localhost\x00".to_vec();
        utf16_key.extend(utf16("inser.appearance"));
        assert_eq!(decode_entry(&utf16_key, &utf16("{}")).map(|e| e.key), Some("inser.appearance".into()));
        assert_eq!(decode_entry(b"VERSION", b"1"), None);
        assert_eq!(decode_entry(b"META:http://localhost:1430", b"\x08\x01"), None);
        assert_eq!(decode_entry(b"METAACCESS:http://localhost:1430", b"\x08\x01"), None);
    }

    #[test]
    fn the_shipped_origin_wins_over_the_dev_one() {
        let e = |origin: &str, value: &str| Entry { origin: origin.into(), key: "k".into(), value: value.into() };
        let chosen = pick(vec![e("http://localhost:1430", "dev"), e("http://tauri.localhost", "app"), e("http://x", "autre")]);
        assert_eq!(chosen["k"].value, "app");
        let chosen = pick(vec![e("http://x", "autre"), e("http://localhost:1430", "dev")]);
        assert_eq!(chosen["k"].value, "dev");
    }

    #[test]
    fn keys_map_to_the_native_files() {
        assert_eq!(target_of("inser.appearance"), Some(PathBuf::from("appearance.json")));
        assert_eq!(
            target_of("inser.agents.hiddenModels"),
            Some(Path::new("agents").join("inser.agents.hiddenModels.json"))
        );
        assert_eq!(target_of("inser.settings"), None);
        assert!(is_dev_only("inser.mock.flags.json") && is_dev_only("inser.harness"));
    }

    /// Une base `localStorage` factice, au format de Chromium, dans `<webview>/Local Storage/leveldb`.
    fn fixture(webview: &Path, pairs: &[(Vec<u8>, Vec<u8>)]) {
        let dir = webview.join("Local Storage").join("leveldb");
        std::fs::create_dir_all(&dir).unwrap();
        let mut db = DB::open(&dir, Options { create_if_missing: true, ..Options::default() }).unwrap();
        db.put(b"VERSION", b"1").unwrap();
        for (k, v) in pairs {
            db.put(k, v).unwrap();
        }
        db.flush().unwrap();
        db.close().unwrap();
    }

    #[test]
    fn import_writes_new_files_once_and_never_overwrites() {
        let root = tempfile::tempdir().unwrap();
        let (webview, data, tmp) = (root.path().join("wv"), root.path().join("data"), root.path().join("tmp"));
        std::fs::create_dir_all(&tmp).unwrap();
        let app = "http://tauri.localhost";
        fixture(
            &webview,
            &[
                (ls_key(app, "inser.appearance"), utf16(r#"{"theme":"light","accent":"blue","fontSize":14}"#)),
                (ls_key(app, "inser.agents.screen"), latin1(r#"{"view":"sessions"}"#)),
                (ls_key(app, "inser.agents.catalog"), latin1(r#"{"repos":[]}"#)),
                (ls_key(app, "inser.agents.projects"), latin1("pas du json")),
                (ls_key(app, "inser.settings"), latin1(r#"{"tabSize":2}"#)),
                (ls_key(app, "inser.mode"), latin1("agents")),
                (ls_key(app, "inser.mock.harnessDown"), latin1("daemon")),
                (ls_key("http://localhost:1430", "inser.agents.screen"), latin1(r#"{"view":"board"}"#)),
                (b"META:http://tauri.localhost".to_vec(), vec![8, 1]),
            ],
        );
        std::fs::create_dir_all(webview.join("IndexedDB").join("http_tauri.localhost_0.indexeddb.leveldb")).unwrap();
        // Un fichier natif déjà là n'est pas touché.
        std::fs::create_dir_all(data.join("agents")).unwrap();
        std::fs::write(data.join("agents").join("inser.agents.catalog.json"), "{\"natif\":true}").unwrap();

        let report = import_from(&webview, &data, &tmp);
        assert_eq!(report.status, Status::Done);
        let keys: Vec<&str> = report.imported.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["inser.agents.screen", "inser.appearance"]);
        assert_eq!(report.kept, ["inser.agents.catalog"]);
        assert!(report.notes.iter().any(|n| n.contains("inser.agents.projects")));
        assert!(report.notes.iter().any(|n| n.contains("IndexedDB")));

        let read = |p: &str| std::fs::read_to_string(data.join(p)).unwrap();
        assert_eq!(read("appearance.json"), r#"{"theme":"light","accent":"blue","fontSize":14}"#);
        assert_eq!(read("agents/inser.agents.screen.json"), r#"{"view":"sessions"}"#);
        assert_eq!(read("agents/inser.agents.catalog.json"), "{\"natif\":true}");
        let archive: Value = serde_json::from_str(&read(ARCHIVE)).unwrap();
        assert_eq!(archive, serde_json::json!({ "inser.mode": "agents", "inser.settings": "{\"tabSize\":2}" }));
        assert!(data.join(MARKER).is_file());
        // La copie de travail est effacée ; la source n'a pas bougé (pas de LOCK pris dessus).
        assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);

        // Seconde fois : rien n'est relu, rien n'est écrit.
        std::fs::remove_file(data.join("appearance.json")).unwrap();
        assert_eq!(import_from(&webview, &data, &tmp).status, Status::AlreadyDone);
        assert!(!data.join("appearance.json").exists());
    }

    #[test]
    fn no_source_leaves_no_marker() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let report = import_from(&root.path().join("absent"), &data, root.path());
        assert_eq!(report.status, Status::NoSource);
        assert!(!data.join(MARKER).exists());
        let paths = Paths { data_dir: None, local_data_dir: None };
        assert_eq!(import_tauri_data(&paths).status, Status::NoDataDir);
    }

    #[test]
    fn an_unreadable_base_is_reported_and_not_retried() {
        let root = tempfile::tempdir().unwrap();
        let (webview, data) = (root.path().join("wv"), root.path().join("data"));
        let dir = webview.join("Local Storage").join("leveldb");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("CURRENT"), "MANIFEST-000009\n").unwrap();
        let report = import_from(&webview, &data, root.path());
        assert!(matches!(report.status, Status::Failed(_)), "{report:?}");
        let marker: serde_json::Value = serde_json::from_slice(&std::fs::read(data.join(MARKER)).unwrap()).unwrap();
        assert!(marker["status"].as_str().unwrap().starts_with("échec : "));
        assert_eq!(import_from(&webview, &data, root.path()).status, Status::AlreadyDone);
    }
}
