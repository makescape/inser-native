//! Persistance des workspaces : dossiers, état d'interface, dernier ouvert.
//!
//! Une base SQLite (`inser.db`, dans le dossier de données de l'application)
//! plutôt qu'un fichier JSON : les écritures de session sont fréquentes (une par
//! seconde au plus pendant l'édition), et SQLite les rend atomiques sans qu'on
//! ait à gérer fichiers temporaires et renommages. Une seule connexion suffit :
//! un seul utilisateur, des requêtes courtes ; l'appelant la garde sous `Mutex`.
//!
//! Une base illisible ne doit jamais empêcher inser de démarrer ni être écrasée
//! (AC-2.7) : elle est renommée en `inser.db.broken-<horodatage>` et une base
//! neuve la remplace, avec un avertissement pour l'utilisateur.
//!
//! Aucun secret n'est écrit (AC-2.8) : un dossier SSH n'est décrit que par son
//! alias, son utilisateur, son hôte, son port et son chemin.
//!
//! L'état d'interface (`state_json`) référence les dossiers par leur id : c'est
//! pourquoi `set_folders` conserve l'id d'un dossier inchangé.

/// US47 : enregistrement d'un export de vue de document, choisi par l'utilisateur.
pub mod document_export;
pub mod export;
/// US48 : partage invité d'une version figée et expurgée, commentaires par version.
pub mod guest;
/// US46 : bibliothèque de projet, versions immuables et autorité de versions commune.
pub mod library;
mod schema;

use crate::i18n::tr;
use crate::tr_format;
use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, ErrorCode, OptionalExtension, Row};
use serde::{Deserialize, Serialize, Serializer};
use sha1::{Digest, Sha1};

pub use export::ImportError;

/// Nom du fichier de base dans le dossier de données.
pub const DB_FILE: &str = "inser.db";

/// Version du format de `state_json` écrite par `save_session`.
pub const SESSION_VERSION: i64 = 1;

/// Clé de `meta` qui retient le dernier workspace ouvert.
const META_LAST: &str = "last_workspace";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{prefix}{0}", prefix = tr("Workspace database: ", "base des workspaces : "))]
    Sqlite(#[from] rusqlite::Error),
    #[error("{prefix}{0}", prefix = tr("Workspace not found: ", "workspace introuvable : "))]
    NotFound(i64),
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Import(#[from] ImportError),
    /// La base n'a pas pu être ouverte au lancement : les workspaces ne sont
    /// ni lus ni enregistrés pendant cette session.
    #[error("{prefix}{0}", prefix = tr("Workspaces unavailable: ", "workspaces indisponibles : "))]
    Unavailable(String),
}

impl StoreError {
    fn kind(&self) -> &'static str {
        match self {
            StoreError::Unavailable(_) => "unavailable",
            StoreError::Sqlite(_) => "database",
            StoreError::NotFound(_) => "notFound",
            StoreError::Io(_) => "io",
            StoreError::Import(e) => e.kind.as_str(),
        }
    }
}

/// Vu du frontend, toute erreur vaut `{ kind, message }` ; une erreur d'import
/// garde son `kind` propre (`notJson`, `badFormat`, `futureVersion`, `io`).
impl Serialize for StoreError {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut s = serializer.serialize_struct("StoreError", 2)?;
        s.serialize_field("kind", self.kind())?;
        s.serialize_field("message", &self.to_string())?;
        s.end()
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Un dossier d'un workspace, tel que le frontend le décrit et tel qu'il est
/// écrit dans un fichier `.inser-workspace`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FolderSpec {
    Local {
        path: String,
    },
    Ssh {
        alias: String,
        user: String,
        host: String,
        port: u16,
        path: String,
    },
}

impl FolderSpec {
    pub fn path(&self) -> &str {
        match self {
            FolderSpec::Local { path } | FolderSpec::Ssh { path, .. } => path,
        }
    }

    fn kind_str(&self) -> &'static str {
        match self {
            FolderSpec::Local { .. } => "local",
            FolderSpec::Ssh { .. } => "ssh",
        }
    }

    /// Machine du dossier, au format de `MachineKey` : `local` ou
    /// `ssh:<user>@<alias>:<port>`.
    pub fn machine(&self) -> String {
        match self {
            FolderSpec::Local { .. } => "local".to_string(),
            FolderSpec::Ssh { alias, user, port, .. } => format!("ssh:{user}@{alias}:{port}"),
        }
    }

    /// Identité du dossier : deux dossiers de même clé sont le même dossier.
    /// Sert à la signature (AC-5.7) et à la conservation des ids.
    fn identity(&self) -> String {
        let path = match self {
            FolderSpec::Local { path } => normalize_local(path),
            FolderSpec::Ssh { path, .. } => trim_trailing(path, '/'),
        };
        format!("{}\u{0}{}\u{0}{}", self.kind_str(), self.machine(), path)
    }
}

/// Un dossier enregistré : `id` est stable tant que le dossier reste dans le
/// workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderRow {
    pub id: i64,
    pub position: i64,
    #[serde(flatten)]
    pub spec: FolderSpec,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub id: i64,
    /// `None` : workspace « sans titre ».
    pub name: Option<String>,
    /// Fichier `.inser-workspace` d'où il a été importé.
    pub source_file: Option<String>,
    /// Millisecondes depuis l'époque Unix.
    pub created_at: i64,
    pub last_opened: i64,
}

/// Une entrée de la liste des récents.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSummary {
    #[serde(flatten)]
    pub workspace: Workspace,
    pub folders: Vec<FolderRow>,
}

/// Lecture complète d'un workspace.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceData {
    pub workspace: Workspace,
    pub folders: Vec<FolderRow>,
    /// `state_json` tel qu'enregistré, interprété par le frontend.
    pub session: Option<String>,
}

pub struct Store {
    conn: Connection,
}

/// Échec d'ouverture d'un fichier de base.
enum OpenFailure {
    /// Base illisible ou d'une version future : à mettre de côté.
    Broken(String),
    /// Autre erreur (verrou, droits…) : on ne touche pas au fichier.
    Other(StoreError),
}

impl From<rusqlite::Error> for OpenFailure {
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error_code() {
            Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt) => {
                OpenFailure::Broken(tr("This file is corrupted or is not a SQLite database", "fichier corrompu ou qui n'est pas une base SQLite").into())
            }
            _ => OpenFailure::Other(e.into()),
        }
    }
}

impl Store {
    /// Ouvre `dir/inser.db` (en créant le dossier), et applique les migrations.
    ///
    /// Une base corrompue ou d'une version future est mise de côté puis
    /// remplacée par une base neuve : le second membre est alors l'avertissement
    /// à montrer. L'erreur n'est rendue que si aucune base n'a pu être ouverte.
    pub fn open(dir: &Path) -> Result<(Store, Option<String>)> {
        fs::create_dir_all(dir).map_err(|e| {
            StoreError::Io(tr_format!("Could not create folder {}: {e}", "création du dossier impossible : {} : {e}", dir.display()))
        })?;
        let path = dir.join(DB_FILE);
        match Self::open_file(&path) {
            Ok(store) => Ok((store, None)),
            Err(OpenFailure::Other(e)) => Err(e),
            Err(OpenFailure::Broken(reason)) => {
                let aside = set_aside(&path)?;
                let store = Self::open_file(&path).map_err(|f| match f {
                    OpenFailure::Other(e) => e,
                    OpenFailure::Broken(r) => StoreError::Io(tr_format!("Could not read the new database: {r}", "base neuve illisible : {r}")),
                })?;
                let warning = tr_format!(
                        "Could not read saved workspaces ({reason}). Moved the old database to {}",
                        "les workspaces enregistrés n'ont pas pu être lus ({reason}) ; \
                     l'ancienne base a été mise de côté : {}",
                    aside.display()
                );
                Ok((store, Some(warning)))
            }
        }
    }

    /// Base en mémoire, pour les tests.
    #[cfg(test)]
    pub fn open_in_memory() -> Result<Store> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn).map_err(|f| match f {
            OpenFailure::Other(e) => e,
            OpenFailure::Broken(r) => StoreError::Io(r),
        })
    }

    fn open_file(path: &Path) -> std::result::Result<Store, OpenFailure> {
        let conn = Connection::open(path)?;
        // `journal_mode` lit l'en-tête : un fichier qui n'est pas une base
        // échoue ici.
        let _: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        let check: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        if check != "ok" {
            return Err(OpenFailure::Broken(tr_format!("Corrupt database: {check}", "base corrompue : {check}")));
        }
        Self::init(conn)
    }

    fn init(mut conn: Connection) -> std::result::Result<Store, OpenFailure> {
        conn.busy_timeout(std::time::Duration::from_secs(2))?;
        conn.execute_batch("PRAGMA foreign_keys = ON")?;
        schema::migrate(&mut conn).map_err(|e| match e {
            schema::MigrateError::FutureVersion(v) => OpenFailure::Broken(tr_format!(
                    "Database created by a newer version of Inser (schema v{v}). This version supports v{}",
                    "base créée par une version plus récente d'Inser : schéma v{v}, \
                 cette version connaît la v{}",
                schema::VERSION
            )),
            schema::MigrateError::Sqlite(e) => e.into(),
        })?;
        Ok(Store { conn })
    }

    /// Tous les workspaces, du plus récemment ouvert au plus ancien.
    pub fn list(&self) -> Result<Vec<WorkspaceSummary>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, source_file, created_at, last_opened FROM workspaces
             ORDER BY last_opened DESC, id DESC",
        )?;
        let workspaces = stmt
            .query_map([], workspace_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let mut stmt = self.conn.prepare(
            "SELECT workspace_id, id, position, kind, path, ssh_alias, ssh_user, ssh_host, ssh_port
             FROM workspace_folders ORDER BY workspace_id, position, id",
        )?;
        let mut by_ws: HashMap<i64, Vec<FolderRow>> = HashMap::new();
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, folder_from_row(r, 1)?)))?;
        for row in rows {
            let (ws, folder) = row?;
            by_ws.entry(ws).or_default().push(folder);
        }

        Ok(workspaces
            .into_iter()
            .map(|w| WorkspaceSummary {
                folders: by_ws.remove(&w.id).unwrap_or_default(),
                workspace: w,
            })
            .collect())
    }

    /// Lecture complète. Ne change pas `last_opened` : voir `touch`.
    pub fn load(&self, id: i64) -> Result<WorkspaceData> {
        let workspace = self
            .conn
            .query_row(
                "SELECT id, name, source_file, created_at, last_opened FROM workspaces WHERE id = ?1",
                [id],
                workspace_from_row,
            )
            .optional()?
            .ok_or(StoreError::NotFound(id))?;
        let folders = folders_of(&self.conn, id)?;
        let session = self
            .conn
            .query_row(
                "SELECT state_json FROM workspace_session WHERE workspace_id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(WorkspaceData { workspace, folders, session })
    }

    /// Marque le workspace comme ouvert à l'instant.
    pub fn touch(&self, id: i64) -> Result<()> {
        touch_in(&self.conn, id)
    }

    /// Crée un workspace. Sans nom, un workspace sans titre qui a exactement les
    /// mêmes dossiers (dans n'importe quel ordre) est rouvert à la place
    /// (AC-5.7) ; il est alors marqué comme ouvert.
    pub fn create(&mut self, name: Option<String>, folders: &[FolderSpec]) -> Result<WorkspaceData> {
        let name = clean_name(name);
        if name.is_none() {
            let existing: Option<i64> = self
                .conn
                .query_row(
                    "SELECT id FROM workspaces
                     WHERE name IS NULL AND source_file IS NULL AND folders_sig = ?1
                     ORDER BY last_opened DESC, id DESC LIMIT 1",
                    [signature(folders)],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(id) = existing {
                self.touch(id)?;
                return self.load(id);
            }
        }
        let tx = self.conn.transaction()?;
        let id = insert_workspace(&tx, name.as_deref(), None)?;
        set_folders_in(&tx, id, folders)?;
        tx.commit()?;
        self.load(id)
    }

    /// Remplace la liste des dossiers (ajout, retrait, ordre) en une
    /// transaction. Un dossier déjà présent (même type, même machine, même
    /// chemin) garde son id, donc l'état de session qui le référence.
    pub fn set_folders(&mut self, id: i64, folders: &[FolderSpec]) -> Result<Vec<FolderRow>> {
        let tx = self.conn.transaction()?;
        let rows = set_folders_in(&tx, id, folders)?;
        tx.commit()?;
        Ok(rows)
    }

    /// Enregistre l'état d'interface (JSON produit par le frontend).
    pub fn save_session(&self, id: i64, state_json: &str) -> Result<()> {
        ensure_exists(&self.conn, id)?;
        self.conn.execute(
            "INSERT INTO workspace_session (workspace_id, version, state_json, saved_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(workspace_id) DO UPDATE SET
                version = excluded.version,
                state_json = excluded.state_json,
                saved_at = excluded.saved_at",
            params![id, SESSION_VERSION, state_json, now_ms()],
        )?;
        Ok(())
    }

    /// Nomme le workspace ; `None` ou un nom vide le rend « sans titre ».
    pub fn rename(&self, id: i64, name: Option<String>) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE workspaces SET name = ?1 WHERE id = ?2",
            params![clean_name(name), id],
        )?;
        if n == 0 {
            return Err(StoreError::NotFound(id));
        }
        Ok(())
    }

    /// Supprime le workspace, ses dossiers et son état (aucun fichier de projet
    /// n'est touché). Sans effet s'il n'existe plus.
    pub fn delete(&mut self, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM workspaces WHERE id = ?1", [id])?;
        tx.execute(
            "DELETE FROM meta WHERE key = ?1 AND value = ?2",
            params![META_LAST, id.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Dernier workspace ouvert, `None` après « Fermer le workspace » ou s'il a
    /// été supprimé.
    pub fn last(&self) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT w.id FROM meta m JOIN workspaces w ON w.id = CAST(m.value AS INTEGER)
                 WHERE m.key = ?1",
                [META_LAST],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn set_last(&self, id: Option<i64>) -> Result<()> {
        match id {
            Some(id) => self.conn.execute(
                "INSERT INTO meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![META_LAST, id.to_string()],
            )?,
            None => self.conn.execute("DELETE FROM meta WHERE key = ?1", [META_LAST])?,
        };
        Ok(())
    }

    /// Workspace importé depuis ce fichier `.inser-workspace`, s'il existe.
    /// Sans appelant pour l'instant : `import` fait la même recherche dans sa
    /// transaction.
    #[allow(dead_code)]
    pub fn find_by_source(&self, file: &Path) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM workspaces WHERE source_file = ?1",
                [source_key(file)],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Écrit le workspace dans un fichier `.inser-workspace` (AC-6.1, AC-6.2).
    pub fn export(&self, id: i64, file: &Path) -> Result<()> {
        let data = self.load(id)?;
        let specs: Vec<FolderSpec> = data.folders.into_iter().map(|f| f.spec).collect();
        export::export(data.workspace.name.as_deref(), &specs, file)
    }

    /// Importe un fichier `.inser-workspace` et rend l'id du workspace, marqué
    /// comme ouvert. Le même fichier réimporté met à jour le workspace qui en
    /// est issu (nom et dossiers) au lieu d'en créer un autre (AC-6.4).
    pub fn import(&mut self, file: &Path) -> Result<i64> {
        let (name, folders) = export::parse_import(file)?;
        let source = source_key(file);
        let tx = self.conn.transaction()?;
        let existing: Option<i64> = tx
            .query_row("SELECT id FROM workspaces WHERE source_file = ?1", [&source], |r| r.get(0))
            .optional()?;
        let id = match existing {
            Some(id) => {
                tx.execute("UPDATE workspaces SET name = ?1 WHERE id = ?2", params![name, id])?;
                id
            }
            None => insert_workspace(&tx, name.as_deref(), Some(&source))?,
        };
        set_folders_in(&tx, id, &folders)?;
        touch_in(&tx, id)?;
        tx.commit()?;
        Ok(id)
    }
}

fn workspace_from_row(r: &Row) -> rusqlite::Result<Workspace> {
    Ok(Workspace {
        id: r.get(0)?,
        name: r.get(1)?,
        source_file: r.get(2)?,
        created_at: r.get(3)?,
        last_opened: r.get(4)?,
    })
}

/// Lit `id, position, kind, path, ssh_alias, ssh_user, ssh_host, ssh_port`
/// à partir de la colonne `at`.
fn folder_from_row(r: &Row, at: usize) -> rusqlite::Result<FolderRow> {
    let kind: String = r.get(at + 2)?;
    let path: String = r.get(at + 3)?;
    let spec = if kind == "ssh" {
        FolderSpec::Ssh {
            alias: r.get::<_, Option<String>>(at + 4)?.unwrap_or_default(),
            user: r.get::<_, Option<String>>(at + 5)?.unwrap_or_default(),
            host: r.get::<_, Option<String>>(at + 6)?.unwrap_or_default(),
            port: r.get::<_, Option<u16>>(at + 7)?.unwrap_or(22),
            path,
        }
    } else {
        FolderSpec::Local { path }
    };
    Ok(FolderRow { id: r.get(at)?, position: r.get(at + 1)?, spec })
}

fn folders_of(conn: &Connection, id: i64) -> Result<Vec<FolderRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, position, kind, path, ssh_alias, ssh_user, ssh_host, ssh_port
         FROM workspace_folders WHERE workspace_id = ?1 ORDER BY position, id",
    )?;
    let rows = stmt
        .query_map([id], |r| folder_from_row(r, 0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn ensure_exists(conn: &Connection, id: i64) -> Result<()> {
    let found: Option<i64> = conn
        .query_row("SELECT id FROM workspaces WHERE id = ?1", [id], |r| r.get(0))
        .optional()?;
    found.map(|_| ()).ok_or(StoreError::NotFound(id))
}

/// Insère un workspace sans dossier ; `set_folders_in` calcule ensuite sa
/// signature.
fn insert_workspace(conn: &Connection, name: Option<&str>, source: Option<&str>) -> Result<i64> {
    let stamp = next_stamp(conn)?;
    conn.execute(
        "INSERT INTO workspaces (name, source_file, folders_sig, created_at, last_opened)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![name, source, signature(&[]), now_ms(), stamp],
    )?;
    Ok(conn.last_insert_rowid())
}

fn set_folders_in(conn: &Connection, id: i64, folders: &[FolderSpec]) -> Result<Vec<FolderRow>> {
    let n = conn.execute(
        "UPDATE workspaces SET folders_sig = ?1 WHERE id = ?2",
        params![signature(folders), id],
    )?;
    if n == 0 {
        return Err(StoreError::NotFound(id));
    }

    let existing: Vec<(i64, String)> = folders_of(conn, id)?
        .into_iter()
        .map(|f| (f.id, f.spec.identity()))
        .collect();
    let mut used = vec![false; existing.len()];
    let mut out = Vec::with_capacity(folders.len());

    for (position, spec) in folders.iter().enumerate() {
        let position = position as i64;
        let (alias, user, host, port) = match spec {
            FolderSpec::Local { .. } => (None, None, None, None),
            FolderSpec::Ssh { alias, user, host, port, .. } => {
                (Some(alias.as_str()), Some(user.as_str()), Some(host.as_str()), Some(*port))
            }
        };
        let identity = spec.identity();
        let reuse = existing
            .iter()
            .enumerate()
            .position(|(i, (_, key))| !used[i] && *key == identity);
        let folder_id = match reuse {
            Some(i) => {
                used[i] = true;
                let folder_id = existing[i].0;
                // Le chemin peut changer d'écriture (casse, séparateurs) et
                // l'hôte d'un alias être corrigé : on reprend la nouvelle valeur.
                conn.execute(
                    "UPDATE workspace_folders SET position = ?1, path = ?2,
                        ssh_alias = ?3, ssh_user = ?4, ssh_host = ?5, ssh_port = ?6
                     WHERE id = ?7",
                    params![position, spec.path(), alias, user, host, port, folder_id],
                )?;
                folder_id
            }
            None => {
                conn.execute(
                    "INSERT INTO workspace_folders
                        (workspace_id, position, kind, path, ssh_alias, ssh_user, ssh_host, ssh_port)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![id, position, spec.kind_str(), spec.path(), alias, user, host, port],
                )?;
                conn.last_insert_rowid()
            }
        };
        out.push(FolderRow { id: folder_id, position, spec: spec.clone() });
    }

    for (i, (folder_id, _)) in existing.iter().enumerate() {
        if !used[i] {
            conn.execute("DELETE FROM workspace_folders WHERE id = ?1", [folder_id])?;
        }
    }
    Ok(out)
}

fn touch_in(conn: &Connection, id: i64) -> Result<()> {
    let stamp = next_stamp(conn)?;
    let n = conn.execute(
        "UPDATE workspaces SET last_opened = ?1 WHERE id = ?2",
        params![stamp, id],
    )?;
    if n == 0 {
        return Err(StoreError::NotFound(id));
    }
    Ok(())
}

/// Horodatage d'ouverture strictement supérieur à tous les autres : deux
/// ouvertures dans la même milliseconde restent ordonnées dans les récents.
fn next_stamp(conn: &Connection) -> Result<i64> {
    let max: i64 = conn.query_row(
        "SELECT COALESCE(MAX(last_opened), 0) FROM workspaces",
        [],
        |r| r.get(0),
    )?;
    Ok(now_ms().max(max + 1))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn clean_name(name: Option<String>) -> Option<String> {
    name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty())
}

/// Signature d'un jeu de dossiers, indépendante de l'ordre (AC-5.7).
fn signature(folders: &[FolderSpec]) -> String {
    let mut keys: Vec<String> = folders.iter().map(FolderSpec::identity).collect();
    keys.sort();
    let digest = Sha1::digest(keys.join("\n").as_bytes());
    data_encoding::HEXLOWER.encode(&digest)
}

/// Chemin local comparable : sous Windows, insensible à la casse et aux
/// séparateurs.
fn normalize_local(path: &str) -> String {
    if cfg!(windows) {
        let p = path.replace('/', "\\").to_lowercase();
        // `C:\` garde sa barre finale, `C:\a\` la perd.
        if p.len() == 3 && p.ends_with(":\\") {
            p
        } else {
            trim_trailing(&p, '\\')
        }
    } else {
        trim_trailing(path, '/')
    }
}

fn trim_trailing(path: &str, sep: char) -> String {
    let trimmed = path.trim_end_matches(sep);
    if trimmed.is_empty() && !path.is_empty() {
        sep.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Deux composants de chemin local sont-ils égaux (sans casse sous Windows) ?
pub(crate) fn same_component(a: &Component, b: &Component) -> bool {
    if cfg!(windows) {
        a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// Chemin canonique d'un fichier importé, tel que rangé dans `source_file`.
/// Sous Windows, le préfixe `\\?\` de `canonicalize` est retiré.
fn source_key(file: &Path) -> String {
    let path = fs::canonicalize(file)
        .or_else(|_| std::path::absolute(file))
        .unwrap_or_else(|_| file.to_path_buf());
    strip_verbatim(&path.to_string_lossy())
}

fn strip_verbatim(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        path.to_string()
    }
}

/// Renomme la base illisible et ses fichiers `-wal` / `-shm` en
/// `inser.db.broken-<horodatage>`, sans jamais écraser un fichier existant.
fn set_aside(path: &Path) -> Result<PathBuf> {
    let stamp = utc_stamp(SystemTime::now());
    let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut aside = path.with_file_name(format!("{file_name}.broken-{stamp}"));
    let mut n = 1;
    while aside.exists() {
        aside = path.with_file_name(format!("{file_name}.broken-{stamp}-{n}"));
        n += 1;
    }
    fs::rename(path, &aside).map_err(|e| {
        StoreError::Io(tr_format!("Could not move {} aside: {e}", "mise de côté impossible : {} : {e}", path.display()))
    })?;
    for suffix in ["-wal", "-shm"] {
        let side = PathBuf::from(format!("{}{suffix}", path.display()));
        if side.exists() {
            let target = PathBuf::from(format!("{}{suffix}", aside.display()));
            fs::rename(&side, &target).map_err(|e| {
                StoreError::Io(tr_format!("Could not move {} aside: {e}", "mise de côté impossible : {} : {e}", side.display()))
            })?;
        }
    }
    Ok(aside)
}

/// `AAAAMMJJ-HHMMSS` en UTC, sans dépendance de calendrier.
fn utc_stamp(t: SystemTime) -> String {
    let secs = t.duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Algorithme « civil_from_days » de Howard Hinnant.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn local(p: &str) -> FolderSpec {
        FolderSpec::Local { path: p.to_string() }
    }

    fn ssh(path: &str) -> FolderSpec {
        FolderSpec::Ssh {
            alias: "vps".into(),
            user: "deploy".into(),
            host: "vps.example".into(),
            port: 22,
            path: path.into(),
        }
    }

    fn mem() -> Store {
        Store::open_in_memory().unwrap()
    }

    fn count(store: &Store, table: &str) -> i64 {
        store
            .conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    fn broken_files(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("inser.db.broken-"))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn base_neuve_migree_et_persistante() {
        let dir = tempfile::tempdir().unwrap();
        let (mut store, warning) = Store::open(dir.path()).unwrap();
        assert!(warning.is_none());
        let v: i64 = store.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, schema::VERSION);
        let mode: String = store.conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
        assert_eq!(mode.to_lowercase(), "wal");
        let fk: i64 = store.conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0)).unwrap();
        assert_eq!(fk, 1);
        let id = store.create(Some("Lab".into()), &[local("/a")]).unwrap().workspace.id;
        drop(store);

        let (store, warning) = Store::open(dir.path()).unwrap();
        assert!(warning.is_none());
        assert_eq!(store.load(id).unwrap().workspace.name.as_deref(), Some("Lab"));
        assert!(broken_files(dir.path()).is_empty());
    }

    #[test]
    fn crud_et_suppression_en_cascade() {
        let mut store = mem();
        let data = store.create(Some("  Lab ".into()), &[local("/a"), ssh("/srv/app")]).unwrap();
        let id = data.workspace.id;
        assert_eq!(data.workspace.name.as_deref(), Some("Lab"));
        assert_eq!(data.folders.len(), 2);
        assert_eq!(data.folders[1].spec, ssh("/srv/app"));
        assert_eq!(data.folders[1].position, 1);
        assert!(data.session.is_none());

        store.save_session(id, r#"{"v":1}"#).unwrap();
        store.save_session(id, r#"{"v":1,"tabs":[]}"#).unwrap();
        assert_eq!(store.load(id).unwrap().session.as_deref(), Some(r#"{"v":1,"tabs":[]}"#));

        store.rename(id, Some("Autre".into())).unwrap();
        assert_eq!(store.load(id).unwrap().workspace.name.as_deref(), Some("Autre"));
        store.rename(id, Some("   ".into())).unwrap();
        assert_eq!(store.load(id).unwrap().workspace.name, None);

        let list = store.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].folders.len(), 2);

        store.delete(id).unwrap();
        assert!(store.list().unwrap().is_empty());
        assert_eq!(count(&store, "workspace_folders"), 0);
        assert_eq!(count(&store, "workspace_session"), 0);
        assert!(matches!(store.load(id), Err(StoreError::NotFound(_))));
        assert!(matches!(store.rename(id, None), Err(StoreError::NotFound(_))));
        assert!(matches!(store.save_session(id, "{}"), Err(StoreError::NotFound(_))));
        assert!(matches!(store.set_folders(id, &[]), Err(StoreError::NotFound(_))));
        store.delete(id).unwrap();
    }

    #[test]
    fn liste_triee_par_derniere_ouverture() {
        let mut store = mem();
        let a = store.create(Some("a".into()), &[]).unwrap().workspace.id;
        let b = store.create(Some("b".into()), &[]).unwrap().workspace.id;
        let ids: Vec<i64> = store.list().unwrap().iter().map(|w| w.workspace.id).collect();
        assert_eq!(ids, vec![b, a]);
        store.touch(a).unwrap();
        let ids: Vec<i64> = store.list().unwrap().iter().map(|w| w.workspace.id).collect();
        assert_eq!(ids, vec![a, b]);
    }

    #[test]
    fn set_folders_conserve_les_ids() {
        let mut store = mem();
        let data = store.create(Some("w".into()), &[local("/a"), ssh("/srv")]).unwrap();
        let (id_a, id_s) = (data.folders[0].id, data.folders[1].id);
        let sig_before: String = store
            .conn
            .query_row("SELECT folders_sig FROM workspaces", [], |r| r.get(0))
            .unwrap();

        let rows = store
            .set_folders(data.workspace.id, &[ssh("/srv/"), local("/c"), local("/a")])
            .unwrap();
        assert_eq!(rows[0].id, id_s);
        assert_eq!(rows[2].id, id_a);
        assert!(rows[1].id != id_a && rows[1].id != id_s);
        assert_eq!(rows.iter().map(|r| r.position).collect::<Vec<_>>(), vec![0, 1, 2]);
        assert_eq!(store.load(data.workspace.id).unwrap().folders, rows);

        let sig_after: String = store
            .conn
            .query_row("SELECT folders_sig FROM workspaces", [], |r| r.get(0))
            .unwrap();
        assert_ne!(sig_before, sig_after);

        // Même alias mais autre utilisateur : autre machine, autre dossier.
        let other = FolderSpec::Ssh {
            alias: "vps".into(),
            user: "root".into(),
            host: "vps.example".into(),
            port: 22,
            path: "/srv".into(),
        };
        let rows = store.set_folders(data.workspace.id, &[other, local("/a")]).unwrap();
        assert_ne!(rows[0].id, id_s);
        assert_eq!(rows[1].id, id_a);
        assert_eq!(count(&store, "workspace_folders"), 2);
    }

    #[cfg(windows)]
    #[test]
    fn chemins_windows_sans_casse_ni_separateur() {
        let mut store = mem();
        let a = store.create(None, &[local(r"C:\Lab\inser")]).unwrap();
        let b = store.create(None, &[local("c:/lab/INSER/")]).unwrap();
        assert_eq!(a.workspace.id, b.workspace.id);
        let rows = store.set_folders(a.workspace.id, &[local(r"C:\LAB\inser\")]).unwrap();
        assert_eq!(rows[0].id, a.folders[0].id);
        assert_eq!(normalize_local(r"C:\"), r"c:\");
    }

    #[test]
    fn sans_titre_rouvert_par_signature() {
        let mut store = mem();
        let first = store.create(None, &[local("/a"), local("/b")]).unwrap().workspace.id;
        // Même jeu de dossiers, autre ordre : même workspace.
        let again = store.create(None, &[local("/b"), local("/a")]).unwrap().workspace.id;
        assert_eq!(first, again);
        // Un sous-ensemble est un autre workspace.
        let other = store.create(None, &[local("/a")]).unwrap().workspace.id;
        assert_ne!(other, first);
        // Un workspace nommé n'est jamais réutilisé, ni ne capte les sans titre.
        let named = store.create(Some("Lab".into()), &[local("/a"), local("/b")]).unwrap().workspace.id;
        assert_ne!(named, first);
        let named2 = store.create(Some("Lab".into()), &[local("/a"), local("/b")]).unwrap().workspace.id;
        assert_ne!(named2, named);
        store.rename(first, Some("Nommé".into())).unwrap();
        let fresh = store.create(None, &[local("/a"), local("/b")]).unwrap().workspace.id;
        assert!(![first, named, named2].contains(&fresh));
        // Le workspace rouvert passe en tête des récents.
        store.create(None, &[local("/a")]).unwrap();
        assert_eq!(store.list().unwrap()[0].workspace.id, other);
    }

    #[test]
    fn dernier_workspace() {
        let mut store = mem();
        assert_eq!(store.last().unwrap(), None);
        let id = store.create(None, &[local("/a")]).unwrap().workspace.id;
        store.set_last(Some(id)).unwrap();
        assert_eq!(store.last().unwrap(), Some(id));
        store.set_last(None).unwrap();
        assert_eq!(store.last().unwrap(), None);
        store.set_last(Some(id)).unwrap();
        store.delete(id).unwrap();
        assert_eq!(store.last().unwrap(), None);
        assert_eq!(count(&store, "meta"), 0);
    }

    #[test]
    fn mise_de_cote_sans_ecraser() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DB_FILE);
        for (suffix, content) in [("", "db1"), ("-wal", "wal"), ("-shm", "shm")] {
            fs::write(format!("{}{suffix}", path.display()), content).unwrap();
        }
        let first = set_aside(&path).unwrap();
        fs::write(&path, "db2").unwrap();
        let second = set_aside(&path).unwrap();
        assert_ne!(first, second);
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(&first).unwrap(), "db1");
        assert_eq!(fs::read_to_string(&second).unwrap(), "db2");
        assert_eq!(fs::read_to_string(format!("{}-wal", first.display())).unwrap(), "wal");
        assert_eq!(fs::read_to_string(format!("{}-shm", first.display())).unwrap(), "shm");
    }

    #[test]
    fn fichier_non_sqlite_mis_de_cote() {
        let dir = tempfile::tempdir().unwrap();
        let junk = b"ceci n'est pas une base SQLite, mais un fichier quelconque assez long".repeat(20);
        fs::write(dir.path().join(DB_FILE), &junk).unwrap();

        let (mut store, warning) = Store::open(dir.path()).unwrap();
        let warning = warning.expect("un avertissement");
        assert!(warning.contains("Could not read saved workspaces"), "{warning}");

        let broken = broken_files(dir.path());
        assert_eq!(broken.len(), 1, "{broken:?}");
        assert_eq!(fs::read(dir.path().join(&broken[0])).unwrap(), junk);

        // La base neuve fonctionne.
        store.create(None, &[local("/a")]).unwrap();
        assert_eq!(store.list().unwrap().len(), 1);
    }

    #[test]
    fn version_future_mise_de_cote() {
        let dir = tempfile::tempdir().unwrap();
        {
            let (mut store, _) = Store::open(dir.path()).unwrap();
            store.create(Some("ancien".into()), &[]).unwrap();
            store.conn.execute_batch("PRAGMA user_version = 99").unwrap();
        }
        let (store, warning) = Store::open(dir.path()).unwrap();
        assert!(warning.unwrap().contains("newer version"));
        assert!(store.list().unwrap().is_empty());
        let broken = broken_files(dir.path());
        let main = broken.iter().find(|n| !n.contains("-wal") && !n.contains("-shm")).unwrap();
        let old = Connection::open(dir.path().join(main)).unwrap();
        let v: i64 = old.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, 99);
    }

    #[test]
    fn aucun_secret_en_base() {
        let mut store = mem();
        let id = store.create(Some("Lab".into()), &[ssh("/srv/app"), local("/a")]).unwrap().workspace.id;
        store.save_session(id, r#"{"v":1}"#).unwrap();
        store.set_last(Some(id)).unwrap();

        let tables: Vec<String> = store
            .conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(tables, ["meta", "workspace_folders", "workspace_session", "workspaces"]);

        let mut columns = Vec::new();
        for t in &tables {
            let mut stmt = store.conn.prepare(&format!("PRAGMA table_info({t})")).unwrap();
            let names = stmt.query_map([], |r| r.get::<_, String>(1)).unwrap();
            for n in names {
                columns.push(format!("{t}.{}", n.unwrap()));
            }
        }
        columns.sort();
        let expected = [
            "meta.key", "meta.value",
            "workspace_folders.id", "workspace_folders.kind", "workspace_folders.path",
            "workspace_folders.position", "workspace_folders.ssh_alias", "workspace_folders.ssh_host",
            "workspace_folders.ssh_port", "workspace_folders.ssh_user", "workspace_folders.workspace_id",
            "workspace_session.saved_at", "workspace_session.state_json", "workspace_session.version",
            "workspace_session.workspace_id",
            "workspaces.created_at", "workspaces.folders_sig", "workspaces.id", "workspaces.last_opened",
            "workspaces.name", "workspaces.source_file",
        ];
        assert_eq!(columns, expected);

        // Les seules valeurs texte d'un dossier SSH sont celles de la cible.
        let texts: Vec<Option<String>> = store
            .conn
            .prepare(
                "SELECT kind FROM workspace_folders UNION ALL SELECT path FROM workspace_folders
                 UNION ALL SELECT ssh_alias FROM workspace_folders UNION ALL SELECT ssh_user FROM workspace_folders
                 UNION ALL SELECT ssh_host FROM workspace_folders",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        let allowed = ["ssh", "local", "/srv/app", "/a", "vps", "deploy", "vps.example"];
        for t in texts.into_iter().flatten() {
            assert!(allowed.contains(&t.as_str()), "valeur inattendue : {t}");
        }
    }

    #[test]
    fn erreur_serialisee_en_kind_message() {
        let v = serde_json::to_value(StoreError::NotFound(3)).unwrap();
        assert_eq!(v, serde_json::json!({ "kind": "notFound", "message": "Workspace not found: 3" }));
    }

    #[test]
    fn dossier_serialise_a_plat() {
        let row = FolderRow { id: 4, position: 0, spec: ssh("/srv") };
        let v = serde_json::to_value(&row).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "id": 4, "position": 0, "kind": "ssh", "alias": "vps", "user": "deploy",
                "host": "vps.example", "port": 22, "path": "/srv"
            })
        );
        assert_eq!(ssh("/srv").machine(), "ssh:deploy@vps:22");
    }

    #[test]
    fn horodatage_utc() {
        let t = UNIX_EPOCH + Duration::from_secs(1_764_423_005); // 2025-11-29 13:30:05 UTC
        assert_eq!(utc_stamp(t), "20251129-133005");
        assert_eq!(utc_stamp(UNIX_EPOCH), "19700101-000000");
    }

    #[test]
    fn prefixe_verbatim_retire() {
        assert_eq!(strip_verbatim(r"\\?\C:\a\b"), r"C:\a\b");
        assert_eq!(strip_verbatim(r"\\?\UNC\srv\share\x"), r"\\srv\share\x");
        assert_eq!(strip_verbatim("/home/a"), "/home/a");
    }
}
