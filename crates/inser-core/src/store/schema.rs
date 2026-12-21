//! Schéma de la base et migrations.
//!
//! La version du schéma est rangée dans `PRAGMA user_version` : 0 pour une base
//! neuve, puis une fonction par version, appliquées dans l'ordre et chacune dans
//! sa transaction. Une base d'une version supérieure à `VERSION` vient d'une
//! version plus récente d'inser : on ne la touche pas, l'appelant la met de côté.

use rusqlite::{Connection, Transaction};

/// Dernière version du schéma connue de ce binaire.
pub const VERSION: i64 = 1;

type Migration = fn(&Transaction) -> rusqlite::Result<()>;

/// `MIGRATIONS[i]` fait passer la base de la version `i` à `i + 1`.
const MIGRATIONS: &[Migration] = &[v1];

#[derive(Debug)]
pub enum MigrateError {
    /// La base vient d'une version future d'inser.
    FutureVersion(i64),
    Sqlite(rusqlite::Error),
}

impl From<rusqlite::Error> for MigrateError {
    fn from(e: rusqlite::Error) -> Self {
        MigrateError::Sqlite(e)
    }
}

/// Lit `user_version` et applique les migrations manquantes.
pub fn migrate(conn: &mut Connection) -> Result<(), MigrateError> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if current > VERSION {
        return Err(MigrateError::FutureVersion(current));
    }
    for (from, step) in MIGRATIONS.iter().enumerate().skip(current.max(0) as usize) {
        let tx = conn.transaction()?;
        step(&tx)?;
        // `PRAGMA` n'accepte pas de paramètre lié : la valeur est un entier à nous.
        tx.execute_batch(&format!("PRAGMA user_version = {}", from as i64 + 1))?;
        tx.commit()?;
    }
    Ok(())
}

/// v1 : workspaces, leurs dossiers, leur état d'interface et les réglages
/// globaux (`meta`). Aucun secret n'a de colonne (AC-2.8).
fn v1(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE meta (
            key   TEXT PRIMARY KEY NOT NULL,
            value TEXT NOT NULL
        );
        CREATE TABLE workspaces (
            id          INTEGER PRIMARY KEY,
            name        TEXT,
            source_file TEXT UNIQUE,
            folders_sig TEXT NOT NULL,
            created_at  INTEGER NOT NULL,
            last_opened INTEGER NOT NULL
        );
        CREATE INDEX workspaces_sig ON workspaces(folders_sig);
        CREATE TABLE workspace_folders (
            id           INTEGER PRIMARY KEY,
            workspace_id INTEGER NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
            position     INTEGER NOT NULL,
            kind         TEXT NOT NULL CHECK (kind IN ('local', 'ssh')),
            path         TEXT NOT NULL,
            ssh_alias    TEXT,
            ssh_user     TEXT,
            ssh_host     TEXT,
            ssh_port     INTEGER
        );
        CREATE INDEX workspace_folders_ws ON workspace_folders(workspace_id, position);
        CREATE TABLE workspace_session (
            workspace_id INTEGER PRIMARY KEY NOT NULL
                         REFERENCES workspaces(id) ON DELETE CASCADE,
            version      INTEGER NOT NULL,
            state_json   TEXT NOT NULL,
            saved_at     INTEGER NOT NULL
        );",
    )
}
