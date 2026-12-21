//! Fichier `.inser-workspace` : partage d'un workspace hors de la base (US-6).
//!
//! Un JSON lisible qui ne contient que le nom et les dossiers, jamais l'état
//! d'interface ni un secret. Les dossiers locaux rangés sous le dossier du
//! fichier y sont notés en chemins relatifs (AC-6.2), pour que le fichier reste
//! valable une fois copié ailleurs avec les projets.
//!
//! La lecture est stricte sur l'enveloppe (`format`, `version`) mais ignore les
//! champs inconnus : une version mineure future reste lisible.

use crate::i18n::tr;
use crate::tr_format;
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use super::{same_component, FolderSpec, StoreError};

pub const FORMAT: &str = "inser-workspace";
pub const VERSION: u64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ImportErrorKind {
    NotJson,
    BadFormat,
    FutureVersion,
    Io,
}

impl ImportErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ImportErrorKind::NotJson => "notJson",
            ImportErrorKind::BadFormat => "badFormat",
            ImportErrorKind::FutureVersion => "futureVersion",
            ImportErrorKind::Io => "io",
        }
    }
}

/// Fichier de workspace refusé, avec un message en français (AC-6.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("{message}")]
pub struct ImportError {
    pub kind: ImportErrorKind,
    pub message: String,
}

impl ImportError {
    fn new(kind: ImportErrorKind, message: impl fmt::Display) -> Self {
        ImportError { kind, message: message.to_string() }
    }

    fn bad(message: impl fmt::Display) -> Self {
        Self::new(ImportErrorKind::BadFormat, message)
    }
}

#[derive(Serialize)]
struct FileOut<'a> {
    format: &'static str,
    version: u64,
    name: Option<&'a str>,
    folders: Vec<FolderSpec>,
}

/// Écrit `file`, joliment indenté. Les dossiers locaux situés sous le dossier
/// du fichier sont écrits relativement à lui, avec `/` (lisible partout).
pub fn export(name: Option<&str>, folders: &[FolderSpec], file: &Path) -> Result<(), StoreError> {
    let file = std::path::absolute(file).map_err(|e| io_error(tr("Invalid path", "chemin invalide"), file, e))?;
    let base = file.parent().unwrap_or(Path::new(""));
    let folders = folders
        .iter()
        .map(|f| match f {
            FolderSpec::Local { path } => match relative_under(base, Path::new(path)) {
                Some(rel) => FolderSpec::Local { path: slash_path(&rel) },
                None => f.clone(),
            },
            FolderSpec::Ssh { .. } => f.clone(),
        })
        .collect();
    let out = FileOut { format: FORMAT, version: VERSION, name, folders };
    let mut text = serde_json::to_string_pretty(&out)
        .map_err(|e| StoreError::Io(tr_format!("Could not serialize: {e}", "sérialisation impossible : {e}")))?;
    text.push('\n');
    fs::write(&file, text).map_err(|e| io_error(tr("Could not write the file", "écriture impossible"), &file, e))
}

fn io_error(what: &str, file: &Path, e: std::io::Error) -> StoreError {
    StoreError::Io(format!("{what} : {} : {e}", file.display()))
}

/// Lit un fichier `.inser-workspace` : son nom (`None` si absent ou vide) et ses
/// dossiers, les chemins relatifs résolus contre le dossier du fichier.
pub fn parse_import(file: &Path) -> Result<(Option<String>, Vec<FolderSpec>), ImportError> {
    let text = fs::read_to_string(file).map_err(|e| {
        ImportError::new(ImportErrorKind::Io, tr_format!("Could not read {}: {e}", "lecture impossible : {} : {e}", file.display()))
    })?;
    let value: Value = serde_json::from_str(&text).map_err(|e| {
        ImportError::new(ImportErrorKind::NotJson, tr_format!("The file does not contain valid JSON: {e}", "le fichier n'est pas du JSON valide : {e}"))
    })?;
    let obj = value
        .as_object()
        .filter(|o| o.get("format").and_then(Value::as_str) == Some(FORMAT))
        .ok_or_else(|| ImportError::bad(tr("This file is not an Inser workspace", "ce fichier n'est pas un workspace Inser")))?;

    match obj.get("version").and_then(Value::as_u64) {
        Some(v) if v > VERSION => {
            return Err(ImportError::new(
                ImportErrorKind::FutureVersion,
                tr_format!(
                        "This workspace was saved by a newer version of Inser (format v{v}). This version supports v{VERSION}",
                        "ce workspace vient d'une version plus récente d'Inser (format v{v}, \
                     cette version lit la v{VERSION})"
                ),
            ))
        }
        Some(v) if v >= 1 => {}
        _ => return Err(ImportError::bad(tr("Missing or invalid format version", "version du format absente ou invalide"))),
    }

    let name = match obj.get("name") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        Some(_) => return Err(ImportError::bad(tr("Invalid workspace name", "nom du workspace invalide"))),
    };

    let list = obj
        .get("folders")
        .and_then(Value::as_array)
        .ok_or_else(|| ImportError::bad(tr("Missing folder list", "liste des dossiers absente")))?;
    let abs = std::path::absolute(file).unwrap_or_else(|_| file.to_path_buf());
    let base = abs.parent().unwrap_or(Path::new(""));
    let mut folders = Vec::with_capacity(list.len());
    for (i, item) in list.iter().enumerate() {
        let spec: FolderSpec = serde_json::from_value(item.clone())
            .map_err(|e| ImportError::bad(tr_format!("Invalid folder #{}: {e}", "dossier n°{} invalide : {e}", i + 1)))?;
        if spec.path().trim().is_empty() {
            return Err(ImportError::bad(tr_format!("Folder #{} has no path", "dossier n°{} sans chemin", i + 1)));
        }
        let spec = match spec {
            // Un fichier reçu ne doit pas faire joindre un partage réseau sans
            // confirmation (sous Windows, l'accès envoie le condensé NTLM).
            FolderSpec::Local { path } if is_network_path(&path) => {
                return Err(ImportError::bad(tr_format!(
                        "Network path rejected during import: {path} (add it manually if you trust it)",
                        "chemin réseau refusé à l'import : {path} (ajoutez-le à la main si vous lui faites confiance)"
                )))
            }
            FolderSpec::Local { path } if !Path::new(&path).is_absolute() => {
                let joined = relative_join(base, &path).ok_or_else(|| {
                    ImportError::bad(tr_format!("Folder #{}: invalid relative path: {path}", "dossier n°{} : chemin relatif invalide : {path}", i + 1))
                })?;
                FolderSpec::Local { path: joined.to_string_lossy().into_owned() }
            }
            other => other,
        };
        folders.push(spec);
    }
    Ok((name, folders))
}

/// `path` relatif à `base` s'il se trouve dessous (`.` s'il lui est égal).
fn relative_under(base: &Path, path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || !base.is_absolute() {
        return None;
    }
    let mut rest = path.components().filter(|c| *c != Component::CurDir);
    for b in base.components().filter(|c| *c != Component::CurDir) {
        match rest.next() {
            Some(p) if same_component(&b, &p) => {}
            _ => return None,
        }
    }
    let rel: PathBuf = rest.collect();
    if rel.components().any(|c| c == Component::ParentDir) {
        return None;
    }
    Some(if rel.as_os_str().is_empty() { PathBuf::from(".") } else { rel })
}

/// Chemin relatif écrit avec `/`, quel que soit le système.
fn slash_path(rel: &Path) -> String {
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Chemin réseau : `\\hôte\partage`, `//hôte/partage`, `\\?\UNC\…` (et tout
/// chemin qui commence par deux séparateurs).
fn is_network_path(path: &str) -> bool {
    let mut chars = path.trim_start().chars();
    matches!((chars.next(), chars.next()), (Some('/' | '\\'), Some('/' | '\\')))
}

/// `base` joint au chemin relatif `rel` (séparé par `/` ou `\`), avec `.` et
/// `..` résolus sans toucher au disque. Un chemin absolu d'un autre système
/// (`/home/…` sous Windows, `C:\…` ailleurs) est gardé tel quel : il sera
/// signalé introuvable. `None` si un segment n'est pas un simple nom (`C:x`
/// sous Windows).
fn relative_join(base: &Path, rel: &str) -> Option<PathBuf> {
    let bytes = rel.as_bytes();
    let drive = bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'/' | b'\\');
    if drive || rel.starts_with(['/', '\\']) {
        return Some(PathBuf::from(rel));
    }
    let mut out = base.to_path_buf();
    for segment in rel.split(['/', '\\']) {
        match segment {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            name => {
                let mut parts = Path::new(name).components();
                match (parts.next(), parts.next()) {
                    (Some(Component::Normal(_)), None) => out.push(name),
                    _ => return None,
                }
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::super::Store;
    use super::*;

    fn local(p: &Path) -> FolderSpec {
        FolderSpec::Local { path: p.to_string_lossy().into_owned() }
    }

    fn ssh() -> FolderSpec {
        FolderSpec::Ssh {
            alias: "vps".into(),
            user: "deploy".into(),
            host: "vps.example".into(),
            port: 22,
            path: "/srv/app".into(),
        }
    }

    #[test]
    fn aller_retour_avec_chemins_relatifs() {
        let root = tempfile::tempdir().unwrap();
        let lab = root.path().join("Lab");
        let elsewhere = tempfile::tempdir().unwrap();
        let folders = vec![
            local(&lab.join("inser")),
            local(&lab.join("api").join("sub")),
            local(elsewhere.path()),
            ssh(),
            local(&lab),
        ];
        fs::create_dir_all(&lab).unwrap();
        let file = lab.join("lab.inser-workspace");
        export(Some("Lab"), &folders, &file).unwrap();

        let raw: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(raw["format"], "inser-workspace");
        assert_eq!(raw["version"], 1);
        assert_eq!(raw["name"], "Lab");
        let paths: Vec<&str> = raw["folders"].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap()).collect();
        assert_eq!(paths[0], "inser");
        // Séparateur `/` sur tous les systèmes.
        assert_eq!(paths[1], "api/sub");
        assert_eq!(paths[2], elsewhere.path().to_string_lossy());
        assert_eq!(paths[3], "/srv/app");
        assert_eq!(paths[4], ".");
        assert_eq!(raw["folders"][3]["alias"], "vps");
        assert_eq!(raw["folders"][3]["kind"], "ssh");

        let (name, back) = parse_import(&file).unwrap();
        assert_eq!(name.as_deref(), Some("Lab"));
        assert_eq!(back, folders);
    }

    #[test]
    fn dossier_hors_du_dossier_du_fichier_reste_absolu() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().join("Lab");
        // Préfixe textuel commun mais autre dossier.
        assert_eq!(relative_under(&base, &root.path().join("Lab2").join("x")), None);
        assert_eq!(relative_under(&base, root.path()), None);
        assert_eq!(relative_under(&base, Path::new("relatif")), None);
    }

    #[cfg(windows)]
    #[test]
    fn comparaison_sans_casse_sous_windows() {
        assert_eq!(
            relative_under(Path::new(r"C:\Lab"), Path::new(r"c:\lab\Inser")),
            Some(PathBuf::from("Inser"))
        );
    }

    #[test]
    fn chemin_relatif_avec_parent_resolu() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("ws").join("a.inser-workspace");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(
            &file,
            r#"{ "format": "inser-workspace", "version": 1, "folders": [
                { "kind": "local", "path": "../projets/inser" },
                { "kind": "local", "path": "./x", "inconnu": true }
            ], "futur": 1 }"#,
        )
        .unwrap();
        let (name, folders) = parse_import(&file).unwrap();
        assert_eq!(name, None);
        assert_eq!(folders[0], local(&root.path().join("projets").join("inser")));
        assert_eq!(folders[1], local(&root.path().join("ws").join("x")));
    }

    fn import_file(folders: &str) -> (tempfile::TempDir, Result<Vec<FolderSpec>, ImportError>) {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("w.inser-workspace");
        fs::write(&file, format!(r#"{{ "format": "inser-workspace", "version": 1, "folders": {folders} }}"#)).unwrap();
        let result = parse_import(&file).map(|(_, f)| f);
        (root, result)
    }

    #[test]
    fn chemins_relatifs_avec_l_un_ou_l_autre_separateur() {
        let (root, folders) =
            import_file(r#"[{ "kind": "local", "path": "a/b" }, { "kind": "local", "path": "c\\d\\..\\e" }]"#);
        let folders = folders.unwrap();
        assert_eq!(folders[0], local(&root.path().join("a").join("b")));
        assert_eq!(folders[1], local(&root.path().join("c").join("e")));
    }

    #[test]
    fn chemins_reseau_refuses_a_l_import() {
        for unc in [r"\\\\hote\\partage", "//hote/partage", r"\\\\?\\UNC\\hote\\partage", r"\\/hote/partage"] {
            let (_root, result) = import_file(&format!(r#"[{{ "kind": "local", "path": "{unc}" }}]"#));
            let err = result.unwrap_err();
            assert_eq!(err.kind, ImportErrorKind::BadFormat, "{unc}");
            assert!(err.message.starts_with("Network path rejected during import: "), "{}", err.message);
        }
        // Un chemin SSH n'est pas concerné, ni un chemin local ordinaire.
        let (_root, ok) = import_file(
            r#"[{ "kind": "ssh", "alias": "vps", "user": "u", "host": "h", "port": 22, "path": "//srv" },
                { "kind": "local", "path": "x" }]"#,
        );
        assert!(ok.is_ok());
        assert!(is_network_path(r"\\hote\partage"));
        assert!(!is_network_path(r"C:\Lab"));
        assert!(!is_network_path("/home/me"));
    }

    #[cfg(windows)]
    #[test]
    fn segment_avec_lecteur_refuse() {
        let (_root, result) = import_file(r#"[{ "kind": "local", "path": "a/C:x" }]"#);
        assert_eq!(result.unwrap_err().kind, ImportErrorKind::BadFormat);
    }

    #[test]
    fn reimport_sans_doublon() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("lab.inser-workspace");
        let a = root.path().join("a");
        let b = root.path().join("b");
        export(Some("Lab"), &[local(&a), ssh()], &file).unwrap();

        let mut store = Store::open_in_memory().unwrap();
        let id = store.import(&file).unwrap();
        let first = store.load(id).unwrap();
        assert_eq!(first.workspace.name.as_deref(), Some("Lab"));
        assert!(first.workspace.source_file.is_some());
        assert_eq!(store.find_by_source(&file).unwrap(), Some(id));
        store.save_session(id, r#"{"v":1}"#).unwrap();

        export(Some("Lab 2"), &[ssh(), local(&a), local(&b)], &file).unwrap();
        let again = store.import(&file).unwrap();
        assert_eq!(again, id);
        assert_eq!(store.list().unwrap().len(), 1);
        let second = store.load(id).unwrap();
        assert_eq!(second.workspace.name.as_deref(), Some("Lab 2"));
        assert_eq!(second.folders.len(), 3);
        // Les dossiers inchangés gardent leur id, et l'état est conservé.
        assert_eq!(second.folders[0].id, first.folders[1].id);
        assert_eq!(second.folders[1].id, first.folders[0].id);
        assert_eq!(second.session.as_deref(), Some(r#"{"v":1}"#));

        // Un workspace importé ne capte pas « Ouvrir un dossier… ».
        let opened = store.create(None, &[ssh(), local(&a), local(&b)]).unwrap();
        assert_ne!(opened.workspace.id, id);
    }

    #[test]
    fn export_depuis_la_base() {
        let root = tempfile::tempdir().unwrap();
        let mut store = Store::open_in_memory().unwrap();
        let id = store.create(None, &[local(&root.path().join("p"))]).unwrap().workspace.id;
        let file = root.path().join("w.inser-workspace");
        store.export(id, &file).unwrap();
        let raw: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(raw["name"], Value::Null);
        assert_eq!(raw["folders"][0]["path"], "p");
    }

    fn import_kind(content: Option<&str>) -> ImportError {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("x.inser-workspace");
        if let Some(c) = content {
            fs::write(&file, c).unwrap();
        }
        parse_import(&file).unwrap_err()
    }

    #[test]
    fn erreurs_d_import() {
        assert_eq!(import_kind(None).kind, ImportErrorKind::Io);
        assert_eq!(import_kind(Some("{ pas du json")).kind, ImportErrorKind::NotJson);
        assert_eq!(import_kind(Some(r#"{"format":"autre","version":1,"folders":[]}"#)).kind, ImportErrorKind::BadFormat);
        assert_eq!(import_kind(Some("[1, 2]")).kind, ImportErrorKind::BadFormat);
        assert_eq!(import_kind(Some(r#"{"format":"inser-workspace","folders":[]}"#)).kind, ImportErrorKind::BadFormat);
        assert_eq!(
            import_kind(Some(r#"{"format":"inser-workspace","version":1,"folders":[{"kind":"ftp","path":"/"}]}"#)).kind,
            ImportErrorKind::BadFormat
        );
        assert_eq!(
            import_kind(Some(r#"{"format":"inser-workspace","version":1,"folders":[{"kind":"ssh","path":"/"}]}"#)).kind,
            ImportErrorKind::BadFormat
        );
        let future = import_kind(Some(r#"{"format":"inser-workspace","version":2,"folders":[]}"#));
        assert_eq!(future.kind, ImportErrorKind::FutureVersion);
        assert!(future.message.contains("newer"));

        let v = serde_json::to_value(import_kind(Some("nope"))).unwrap();
        assert_eq!(v["kind"], "notJson");
        assert!(v["message"].as_str().unwrap().starts_with("The file does not contain valid JSON"));
        let v = serde_json::to_value(StoreError::from(import_kind(None))).unwrap();
        assert_eq!(v["kind"], "io");
    }

    #[test]
    fn import_dans_la_base_refuse_sans_rien_creer() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("x.inser-workspace");
        fs::write(&file, "{}").unwrap();
        let mut store = Store::open_in_memory().unwrap();
        assert!(matches!(store.import(&file), Err(StoreError::Import(e)) if e.kind == ImportErrorKind::BadFormat));
        assert!(store.list().unwrap().is_empty());
    }
}
