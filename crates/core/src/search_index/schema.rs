//! The index's SQL schema, migrations and file bookkeeping (booplet-8zm).
//!
//! The one page query, table/index creation, in-place migrations between
//! schema versions, and the prune's file helpers. No search logic here.

use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};

use super::*;

/// The one newest-first page query, built from the bounds that are present.
///
/// Only the clauses a query needs are in the SQL: an `(?n IS NULL OR col = ?n)`
/// shape makes SQLite treat the term as a residual filter, so the time bound
/// stopped being a range and a windowed scan walked the whole index
/// (booplet-8id). A present bound is a plain comparison the planner can use.
pub(super) fn page_sql(query: &Query<'_>) -> (String, Vec<rusqlite::types::Value>) {
    use rusqlite::types::Value;

    let mut sql = String::from(
        "SELECT m.room_id, r.name, m.event_id, m.ts, m.payload
         FROM messages m JOIN rooms r ON r.room_id = m.room_id
         WHERE 1 = 1",
    );
    let mut values: Vec<Value> = Vec::new();
    let clause = |sql: &mut String, values: &mut Vec<Value>, text: &str| {
        sql.push_str(&format!(" AND {text} ?{}", values.len() + 1));
    };
    if let Some(room) = query.room {
        clause(&mut sql, &mut values, "m.room_id =");
        values.push(Value::Text(room.to_string()));
    }
    if let Some(network) = query.network {
        clause(&mut sql, &mut values, "r.network =");
        values.push(Value::Text(network.to_string()));
    }
    if let Some(dm) = query.dm {
        clause(&mut sql, &mut values, "r.is_dm =");
        values.push(Value::Integer(flag(dm)));
    }
    if let Some(since) = query.since_ts {
        clause(&mut sql, &mut values, "m.ts >=");
        values.push(Value::Integer(since));
    }
    if let Some(after) = query.after {
        // The keyset cursor: strictly below this `(ts, event_id)` pair.
        let ts = values.len() + 1;
        sql.push_str(&format!(
            " AND (m.ts < ?{ts} OR (m.ts = ?{ts} AND m.event_id < ?{}))",
            ts + 1
        ));
        values.push(Value::Integer(after.ts));
        values.push(Value::Text(after.event_id.clone()));
    }
    sql.push_str(&format!(
        " ORDER BY m.ts DESC, m.event_id DESC LIMIT ?{}",
        values.len() + 1
    ));
    values.push(Value::Integer(
        i64::try_from(query.scan_cap).unwrap_or(i64::MAX),
    ));
    (sql, values)
}

pub(super) fn configure(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA auto_vacuum = INCREMENTAL;
         PRAGMA foreign_keys = OFF;
         CREATE TABLE IF NOT EXISTS meta (
             k TEXT PRIMARY KEY,
             v TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS rooms (
             room_id        TEXT PRIMARY KEY,
             name           TEXT NOT NULL,
             network        TEXT,
             is_dm          INTEGER NOT NULL DEFAULT 0,
             newest_ts      INTEGER NOT NULL DEFAULT 0,
             backfill_token TEXT,
             backfill_done  INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE IF NOT EXISTS messages (
             room_id  TEXT NOT NULL,
             event_id TEXT NOT NULL,
             ts       INTEGER NOT NULL,
             payload  BLOB NOT NULL,
             PRIMARY KEY (room_id, event_id)
         ) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS messages_ts_event ON messages(ts DESC, event_id DESC);
         CREATE INDEX IF NOT EXISTS messages_room_ts ON messages(room_id, ts DESC, event_id DESC);
         PRAGMA user_version = 3;",
    )
    .context("creating the search index schema")
}

/// Whether an existing file can be read as-is, migrated, or must be rebuilt.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum MetaState {
    Current,
    /// An older schema this build knows how to upgrade in place.
    Migrate,
    /// Another key/account, or a schema this build cannot read.
    Rebuild,
}

pub(super) fn meta_state(conn: &Connection, fingerprint: &str, owner: &str) -> MetaState {
    let read = |key: &str| -> Option<String> {
        conn.query_row("SELECT v FROM meta WHERE k = ?1", params![key], |row| {
            row.get(0)
        })
        .optional()
        .ok()
        .flatten()
    };
    // The key/owner check is the security boundary: a file that belongs to
    // another account is deleted, never migrated or read.
    if read("key_fingerprint").as_deref() != Some(fingerprint)
        || read("owner").as_deref() != Some(owner)
    {
        return MetaState::Rebuild;
    }
    match read("schema").as_deref() {
        Some(SCHEMA_VERSION) => MetaState::Current,
        Some("1" | "2") => MetaState::Migrate,
        _ => MetaState::Rebuild,
    }
}

/// Bring an older file to the current schema, keeping its rows:
///
/// * v1 → v2: `rooms` gains `is_dm` (booplet-cup). A room's kind is refreshed by
///   the next `touch_room`/`index`, and the indexer's startup pass touches every
///   joined room, so an upgraded file is correct after one launch.
/// * v2 → v3: `messages_ts` becomes `messages_ts_event (ts, event_id)`
///   (booplet-8id). The old single-column index forced SQLite to build a temp
///   B-tree for the keyset order; the composite one serves the page directly.
///   The old index is dropped because the composite subsumes it.
///   `messages_room_ts` also gains `event_id`, so a room-scoped page has no
///   tie-break sort either.
///
/// Idempotent, and a file whose `rooms` table is missing is left to
/// [`configure`], which creates the current shape.
pub(super) fn migrate(conn: &Connection) -> Result<()> {
    if has_table(conn, "rooms")? && !has_column(conn, "rooms", "is_dm")? {
        conn.execute(
            "ALTER TABLE rooms ADD COLUMN is_dm INTEGER NOT NULL DEFAULT 0",
            [],
        )
        .context("adding rooms.is_dm")?;
    }
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS messages_ts_event ON messages(ts DESC, event_id DESC);
         DROP INDEX IF EXISTS messages_ts;
         DROP INDEX IF EXISTS messages_room_ts;
         CREATE INDEX messages_room_ts ON messages(room_id, ts DESC, event_id DESC);",
    )
    .context("upgrading the messages timestamp indexes")?;
    Ok(())
}

pub(super) fn has_table(conn: &Connection, table: &str) -> Result<bool> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            params![table],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

pub(super) fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

/// SQLite has no bool: one integer flag, both ways.
pub(super) fn flag(value: bool) -> i64 {
    if value { 1 } else { 0 }
}

pub(super) fn room_progress_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RoomProgress> {
    Ok(RoomProgress {
        room_id: row.get(0)?,
        name: row.get(1)?,
        network: row.get(2)?,
        is_dm: row.get::<_, i64>(3)? != 0,
        newest_ts: row.get(4)?,
        token: row.get(5)?,
        done: row.get::<_, i64>(6)? != 0,
    })
}

pub(super) fn file_bytes(conn: &Connection) -> Result<i64> {
    let page_count: i64 = conn.query_row("PRAGMA page_count", [], |row| row.get(0))?;
    let page_size: i64 = conn.query_row("PRAGMA page_size", [], |row| row.get(0))?;
    Ok(page_count.saturating_mul(page_size))
}

pub(super) fn remove_files(path: &Path) -> Result<()> {
    remove_one(path)?;
    for suffix in ["-wal", "-shm"] {
        remove_one(&PathBuf::from(format!("{}{suffix}", path.display())))?;
    }
    Ok(())
}

pub(super) fn remove_one(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("removing {}", path.display())),
    }
}
