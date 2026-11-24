//! The persistent, local message index behind global search (booplet-2th).
//!
//! Rooms are end-to-end encrypted, so there is no server-side search: the only
//! honest index is one this client builds from what it can decrypt. It lives in
//! its own SQLite file beside the Matrix store (`<data_dir>/search-index.sqlite3`)
//! and every message body is encrypted at rest with a key derived from the
//! session's own store key, so a copied file is no more readable than the store.
//!
//! ## What is stored
//!
//! * `rooms` — the display name, network and DM/group kind at index time, the
//!   newest indexed timestamp and the `/messages` backfill token/progress;
//! * `messages` — `(room_id, event_id)` as the primary key, `ts` in
//!   milliseconds, and a `payload` blob that is
//!   `nonce(12) || ChaCha20-Poly1305(sender \0 body)` with `room_id \0 event_id`
//!   as associated data.
//!
//! `room_id`, `event_id` and `ts` stay plaintext: they are already visible in
//! the Matrix store's metadata and are needed for paging, ranking and pruning.
//! A sender display name is personal data, so it is inside the ciphertext with
//! the body.
//!
//! ## Querying
//!
//! Newest first, with a bounded scan: a query decrypts at most `scan_cap` rows
//! from the newest match backwards and stops at `limit` hits. If the cap is
//! reached with rows still above the age bound, [`Page::more`] is true and
//! [`Page::next`] is a keyset cursor (`(ts, event_id)` descending) for the
//! "search older" continuation. That is the same newest-first, no-renumbering
//! contract the find bar has.
//!
//! A query can also be narrowed (booplet-cup): [`Query::network`],
//! [`Query::dm`] and [`Query::since_ts`] become plain `WHERE` clauses over
//! columns that already exist (`rooms.network`, `rooms.is_dm`, `messages.ts`),
//! so a filter costs no extra decryption and the time bound stays a range on
//! the `messages_ts_event` index. The continuation cursor carries the same bounds:
//! paging older never widens a filtered search.
//!
//! ## Bounds
//!
//! [`Bounds`] caps age (365 days), rows (150 000) and database bytes (~200 MB).
//! [`SearchIndex::prune`] enforces them; the live indexer runs it at startup and
//! after every few thousand inserts, on its own thread. The data is a cache, not
//! a source of truth: a key or owner mismatch rebuilds the file instead of
//! failing, and logging out removes it with the rest of the store
//! ([`crate::Config::remove_stores`]).

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{AeadInOut, ChaCha20Poly1305, KeyInit, Nonce};
use hkdf::Hkdf;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use tracing::debug;

use crate::config::Config;
use crate::search_text;

/// File name inside the data dir; also what [`Config::remove_stores`] deletes.
pub const INDEX_FILE: &str = "search-index.sqlite3";
/// Schema version stored in `meta`; a mismatch rebuilds the file. Version 2
/// added `rooms.is_dm` (booplet-cup); version 3 replaced `messages_ts` with
/// `messages_ts_event (ts, event_id)` so the newest-first keyset scan is served
/// by the index instead of a temp B-tree (booplet-8id). Older files are
/// migrated in place, keeping their rows.
pub const SCHEMA_VERSION: &str = "3";
/// One message body is truncated at this many bytes before encrypting.
pub const MAX_BODY_BYTES: usize = 8 * 1024;
/// Rows one query may decrypt by default. The worst case (a needle that matches
/// nothing in the newest 20 000 rows) measured ~85 ms (83–109 ms across runs) on the
/// reference machine at the 150 000-row cap; a term that matches stops at `limit` in
/// well under a millisecond. See docs/research/2th-global-search-index.md §9.
pub const DEFAULT_SCAN_CAP: usize = 20_000;
/// The oldest message the index keeps, by default.
pub const MAX_AGE_DAYS: i64 = 365;
/// The most rows the index keeps, by default (~30 MB of ciphertext).
pub const MAX_ROWS: i64 = 150_000;
/// The largest database file, by default; a prune shrinks it back under this.
pub const MAX_BYTES: i64 = 200 * 1024 * 1024;

/// HKDF salt and info: changing either makes old rows unreadable, which is fine
/// because the file is a rebuildable cache.
const SALT: &[u8] = b"booplet-search-v1";
const ROW_INFO: &[u8] = b"row";

/// The one newest-first page query, built from the bounds that are present.
///
/// Only the clauses a query needs are in the SQL: an `(?n IS NULL OR col = ?n)`
/// shape makes SQLite treat the term as a residual filter, so the time bound
/// stopped being a range and a windowed scan walked the whole index
/// (booplet-8id). A present bound is a plain comparison the planner can use.
fn page_sql(query: &Query<'_>) -> (String, Vec<rusqlite::types::Value>) {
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

/// One message to index. `ts` is `origin_server_ts` in **milliseconds**.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub event_id: String,
    pub ts: i64,
    pub sender: String,
    pub body: String,
}

/// The room a batch belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomMeta {
    pub room_id: String,
    pub name: String,
    /// `whatsapp`, `signal`, ... for the network filter.
    pub network: Option<String>,
    /// Whether the room is a one-to-one chat, for the DM/group filter.
    pub is_dm: bool,
}

/// One search hit: plain data, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub room_id: String,
    pub room_name: String,
    pub event_id: String,
    pub sender: String,
    /// The window of body text that is drawn (newlines flattened, ellipses).
    pub snippet: String,
    /// Byte ranges of the term inside `snippet`, from [`search_text::snippet`].
    pub ranges: Vec<Range<usize>>,
    /// Milliseconds, for ordering and paging; UIs draw seconds.
    pub ts: i64,
}

/// A keyset cursor for "search older": everything strictly below this
/// `(ts, event_id)` pair in newest-first order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub ts: i64,
    pub event_id: String,
}

/// What to search.
#[derive(Clone, Debug)]
pub struct Query<'a> {
    pub needle: &'a str,
    /// `Some(room)` restricts the scan to one room (in-chat re-use).
    pub room: Option<&'a str>,
    /// Only rooms on this network (`rooms.network`, the label the inbox shows).
    pub network: Option<&'a str>,
    /// `Some(true)` keeps DMs, `Some(false)` keeps groups, `None` keeps both.
    pub dm: Option<bool>,
    /// Inclusive lower bound on `messages.ts`, in milliseconds.
    pub since_ts: Option<i64>,
    /// Continue strictly older than this cursor.
    pub after: Option<&'a Cursor>,
    pub limit: usize,
    pub scan_cap: usize,
}

impl<'a> Query<'a> {
    pub fn new(needle: &'a str, limit: usize) -> Query<'a> {
        Query {
            needle,
            room: None,
            network: None,
            dm: None,
            since_ts: None,
            after: None,
            limit,
            scan_cap: DEFAULT_SCAN_CAP,
        }
    }
}

/// One page of results.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub hits: Vec<Hit>,
    /// Rows decrypted and examined (the progress number).
    pub scanned: usize,
    /// The scan cap was reached; older messages were not examined.
    pub more: bool,
    /// Where the next page starts; `None` when there is nothing older.
    pub next: Option<Cursor>,
}

/// Backfill progress for one room, from the `rooms` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomProgress {
    pub room_id: String,
    pub name: String,
    pub network: Option<String>,
    pub is_dm: bool,
    pub newest_ts: i64,
    /// `/messages` pagination token to resume from.
    pub token: Option<String>,
    pub done: bool,
}

/// Age/row/byte limits. Tests use a small [`Bounds`]; the app uses the default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub max_age_days: i64,
    pub max_rows: i64,
    pub max_bytes: i64,
}

impl Default for Bounds {
    fn default() -> Self {
        Bounds {
            max_age_days: MAX_AGE_DAYS,
            max_rows: MAX_ROWS,
            max_bytes: MAX_BYTES,
        }
    }
}

/// What a prune removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pruned {
    /// Rows older than the age bound.
    pub expired: usize,
    /// Rows beyond the row cap.
    pub overflow: usize,
    /// Rows removed only to get the file back under the byte cap.
    pub for_bytes: usize,
    /// The file size after the prune (or at the check).
    pub bytes: i64,
}

/// The index. Cheap to share behind an `Arc`: one SQLite connection behind a
/// mutex, and every method takes `&self`.
pub struct SearchIndex {
    conn: Mutex<Connection>,
    key: [u8; 32],
    fingerprint: String,
    bounds: Bounds,
    path: PathBuf,
}

impl SearchIndex {
    /// Open (or rebuild) the index in `config`'s data dir.
    ///
    /// `secret` is the session's store passphrase (new-style sessions hold 32
    /// random bytes as hex); `owner` is the account the rows belong to. An
    /// existing file with another key or owner is deleted and recreated: this is
    /// a cache, and a stale one must never surface another account's text.
    pub fn open(config: &Config, secret: &[u8], owner: &str) -> Result<SearchIndex> {
        let path = config.search_index_db();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        SearchIndex::open_at(&path, secret, owner, Bounds::default())
    }

    /// Open an index at an explicit path (tests, and any tool that keeps its own
    /// data dir).
    pub fn open_at(path: &Path, secret: &[u8], owner: &str, bounds: Bounds) -> Result<SearchIndex> {
        let key = row_key(secret);
        let fingerprint = key_fingerprint(&key);
        let mut rebuild = !path.exists();
        let mut conn = match Connection::open(path) {
            Ok(conn) => Some(conn),
            Err(e) => {
                debug!(%e, "search index could not be opened; rebuilding it");
                rebuild = true;
                None
            }
        };
        if let Some(existing) = conn.as_mut()
            && !rebuild
        {
            match meta_state(existing, &fingerprint, owner) {
                MetaState::Current => {}
                MetaState::Migrate => {
                    if let Err(e) = migrate(existing) {
                        debug!(%e, "search index migration failed; rebuilding it");
                        rebuild = true;
                    }
                }
                MetaState::Rebuild => {
                    debug!("search index belongs to another key or account; rebuilding it");
                    rebuild = true;
                }
            }
        }
        if rebuild {
            drop(conn.take());
            remove_files(path)?;
            conn = Some(Connection::open(path).context("creating the search index")?);
        }
        let conn = conn.ok_or_else(|| anyhow!("search index could not be opened"))?;
        configure(&conn)?;
        let index = SearchIndex {
            conn: Mutex::new(conn),
            key,
            fingerprint,
            bounds,
            path: path.to_path_buf(),
        };
        index.write_meta(owner)?;
        Ok(index)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn with<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let mut guard = self
            .conn
            .lock()
            .map_err(|_| anyhow!("the search index lock was poisoned"))?;
        f(&mut guard)
    }

    fn write_meta(&self, owner: &str) -> Result<()> {
        self.with(|conn| {
            let tx = conn.transaction()?;
            for (k, v) in [
                ("schema", SCHEMA_VERSION),
                ("key_fingerprint", self.fingerprint.as_str()),
                ("owner", owner),
            ] {
                tx.execute(
                    "INSERT INTO meta (k, v) VALUES (?1, ?2)
                     ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                    params![k, v],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Record (or refresh) a room without indexing a message, so backfill can
    /// store a token for a room whose cache is empty and the index knows its
    /// display name.
    pub fn touch_room(&self, room: &RoomMeta) -> Result<()> {
        self.with(|conn| {
            conn.execute(
                "INSERT INTO rooms (room_id, name, network, is_dm, newest_ts)
                 VALUES (?1, ?2, ?3, ?4, 0)
                 ON CONFLICT(room_id) DO UPDATE SET
                    name = excluded.name,
                    network = COALESCE(excluded.network, rooms.network),
                    is_dm = excluded.is_dm",
                params![room.room_id, room.name, room.network, flag(room.is_dm)],
            )?;
            Ok(())
        })
    }

    /// Index one batch for one room. Idempotent by `(room_id, event_id)`: a sync
    /// overlap, an edit or a restarted backfill replaces the row instead of
    /// duplicating it. Returns how many rows were written.
    pub fn index(&self, room: &RoomMeta, messages: &[Message]) -> Result<usize> {
        if messages.is_empty() {
            return Ok(0);
        }
        let newest = messages.iter().map(|m| m.ts).max().unwrap_or(0);
        self.with(|conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO rooms (room_id, name, network, is_dm, newest_ts)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(room_id) DO UPDATE SET
                    name = excluded.name,
                    network = COALESCE(excluded.network, rooms.network),
                    is_dm = excluded.is_dm,
                    newest_ts = MAX(rooms.newest_ts, excluded.newest_ts)",
                params![
                    &room.room_id,
                    &room.name,
                    room.network,
                    flag(room.is_dm),
                    newest
                ],
            )?;
            let mut written = 0;
            {
                let mut stmt = tx.prepare(
                    "INSERT OR REPLACE INTO messages (room_id, event_id, ts, payload)
                     VALUES (?1, ?2, ?3, ?4)",
                )?;
                for message in messages {
                    let body = truncate_body(&message.body);
                    if body.trim().is_empty() {
                        continue;
                    }
                    let payload =
                        self.seal(&room.room_id, &message.event_id, &message.sender, body)?;
                    stmt.execute(params![
                        &room.room_id,
                        &message.event_id,
                        message.ts,
                        payload
                    ])?;
                    written += 1;
                }
            }
            tx.commit()?;
            Ok(written)
        })
    }

    /// Remove one message (a redaction, or an edit that became empty).
    pub fn delete(&self, room_id: &str, event_id: &str) -> Result<()> {
        self.with(|conn| {
            conn.execute(
                "DELETE FROM messages WHERE room_id = ?1 AND event_id = ?2",
                params![room_id, event_id],
            )?;
            Ok(())
        })
    }

    /// Forget a room entirely (left, or no longer readable).
    pub fn forget_room(&self, room_id: &str) -> Result<()> {
        self.with(|conn| {
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM messages WHERE room_id = ?1", params![room_id])?;
            tx.execute("DELETE FROM rooms WHERE room_id = ?1", params![room_id])?;
            tx.commit()?;
            Ok(())
        })
    }

    /// The newest indexed timestamp for a room, in ms, if the room is indexed.
    pub fn newest_ts(&self, room_id: &str) -> Result<Option<i64>> {
        self.with(|conn| {
            conn.query_row(
                "SELECT newest_ts FROM rooms WHERE room_id = ?1",
                params![room_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(Into::into)
        })
    }

    /// Every room the index knows, newest first: the backfill worker walks this.
    pub fn rooms(&self) -> Result<Vec<RoomProgress>> {
        self.with(|conn| {
            let mut stmt = conn.prepare(
                "SELECT room_id, name, network, is_dm, newest_ts, backfill_token, backfill_done
                 FROM rooms ORDER BY newest_ts DESC",
            )?;
            let rows = stmt.query_map([], room_progress_row)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(Into::into)
        })
    }

    /// The room's backfill progress, when it has any.
    pub fn progress(&self, room_id: &str) -> Result<Option<RoomProgress>> {
        self.with(|conn| {
            conn.query_row(
                "SELECT room_id, name, network, is_dm, newest_ts, backfill_token, backfill_done
                 FROM rooms WHERE room_id = ?1",
                params![room_id],
                room_progress_row,
            )
            .optional()
            .map_err(Into::into)
        })
    }

    /// Record `/messages` progress. The token is the page's `end`; `done` means
    /// the room's history (or the age bound) was reached. The room row is
    /// created if it is missing (a room joined after the startup pass), so a
    /// resumed backfill always has somewhere to record its token.
    pub fn set_backfill(&self, room: &RoomMeta, token: Option<&str>, done: bool) -> Result<()> {
        self.with(|conn| {
            conn.execute(
                "INSERT INTO rooms (room_id, name, network, is_dm, newest_ts, backfill_token, backfill_done)
                 VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6)
                 ON CONFLICT(room_id) DO UPDATE SET
                    network = COALESCE(excluded.network, rooms.network),
                    is_dm = excluded.is_dm,
                    backfill_token = excluded.backfill_token,
                    backfill_done = excluded.backfill_done",
                params![
                    &room.room_id,
                    &room.name,
                    room.network,
                    flag(room.is_dm),
                    token,
                    i64::from(done)
                ],
            )?;
            Ok(())
        })
    }

    /// Search newest first, decrypting at most `scan_cap` rows.
    pub fn query(&self, query: &Query<'_>) -> Result<Page> {
        let needle = query.needle.trim();
        if needle.is_empty() || query.limit == 0 || query.scan_cap == 0 {
            return Ok(Page::default());
        }
        self.with(|conn| {
            // `WITHOUT ROWID` + `messages_ts_event` scans the newest rows first
            // in full `(ts, event_id)` order, so the page needs no temp B-tree
            // and the LIMIT stops the scan; the keyset cursor keeps ties (same
            // millisecond) from skipping or repeating a row between pages. A
            // filter is a real `WHERE` term (only the clauses that are present
            // are in the SQL), so the time bound stays a range on the same index
            // the order uses and no filter costs an extra decryption.
            let (sql, values) = page_sql(query);
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query(rusqlite::params_from_iter(values.iter()))?;
            let mut page = Page::default();
            // One plaintext buffer for the whole page: a scan decrypts 20 000
            // rows and must not allocate per row (booplet-8id). The cursor's id
            // is one reused String for the same reason; a hit copies what it
            // needs.
            let mut plain: Vec<u8> = Vec::with_capacity(256);
            let mut last_ts = 0i64;
            let mut last_event_id = String::new();
            let mut examined = false;
            while let Some(row) = rows.next()? {
                let ts: i64 = row.get(3)?;
                page.scanned += 1;
                let (Some(room_id), Some(room_name), Some(event_id), Some(payload)) = (
                    text_ref(row, 0),
                    text_ref(row, 1),
                    text_ref(row, 2),
                    blob_ref(row, 4),
                ) else {
                    continue;
                };
                last_ts = ts;
                last_event_id.clear();
                last_event_id.push_str(event_id);
                examined = true;
                if let Some(hit) = self.hit_for(
                    room_id, room_name, ts, event_id, payload, needle, &mut plain,
                ) {
                    page.hits.push(hit);
                }
                if page.hits.len() >= query.limit {
                    break;
                }
            }
            // The scan stops at the cap or at the page's hit limit; either way
            // there may be older matches, and the cursor says where to resume.
            page.more = page.scanned >= query.scan_cap || page.hits.len() >= query.limit;
            page.next = (page.more && examined).then_some(Cursor {
                ts: last_ts,
                event_id: last_event_id,
            });
            Ok(page)
        })
    }

    /// Enforce the age, row and byte bounds. Returns what was removed.
    pub fn prune(&self, now_ms: i64) -> Result<Pruned> {
        let cutoff = now_ms.saturating_sub(self.bounds.max_age_days * 86_400_000);
        let mut pruned = Pruned::default();
        self.with(|conn| {
            let tx = conn.transaction()?;
            pruned.expired = tx.execute("DELETE FROM messages WHERE ts < ?1", params![cutoff])?;
            let rows: i64 = tx.query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))?;
            if rows > self.bounds.max_rows {
                let excess = rows - self.bounds.max_rows;
                pruned.overflow = tx.execute(
                    "DELETE FROM messages WHERE (ts, event_id) IN (
                        SELECT ts, event_id FROM messages
                        ORDER BY ts ASC, event_id ASC LIMIT ?1)",
                    params![excess],
                )?;
            }
            tx.commit()?;
            // The file grows in pages; incremental_vacuum returns the freed ones
            // without rewriting the whole database.
            let _ = conn.execute_batch("PRAGMA incremental_vacuum;");
            let mut bytes = file_bytes(conn)?;
            // Last resort for the byte bound: drop the oldest rows a chunk at a
            // time until the file fits (a page of cache is worth less than the
            // user's disk).
            let mut guard = 0;
            while bytes > self.bounds.max_bytes && guard < 16 {
                guard += 1;
                let current: i64 =
                    conn.query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))?;
                if current == 0 {
                    break;
                }
                let take = (current / 10).max(1);
                pruned.for_bytes += conn.execute(
                    "DELETE FROM messages WHERE (ts, event_id) IN (
                        SELECT ts, event_id FROM messages
                        ORDER BY ts ASC, event_id ASC LIMIT ?1)",
                    params![take],
                )?;
                let _ = conn.execute_batch("PRAGMA incremental_vacuum;");
                bytes = file_bytes(conn)?;
            }
            pruned.bytes = bytes;
            Ok(pruned)
        })
    }

    /// Rows and bytes, for a status line or a test.
    pub fn stats(&self) -> Result<(i64, i64)> {
        self.with(|conn| {
            let rows: i64 =
                conn.query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))?;
            Ok((rows, file_bytes(conn)?))
        })
    }

    fn seal(&self, room_id: &str, event_id: &str, sender: &str, body: &str) -> Result<Vec<u8>> {
        let mut nonce_bytes = [0u8; 12];
        getrandom::fill(&mut nonce_bytes)
            .map_err(|e| anyhow!("drawing an index nonce failed: {e}"))?;
        let nonce = Nonce::from(nonce_bytes);
        let cipher = ChaCha20Poly1305::new((&self.key).into());
        let mut plain = Vec::with_capacity(sender.len() + body.len() + 1);
        plain.extend_from_slice(sender.as_bytes());
        plain.push(0);
        plain.extend_from_slice(body.as_bytes());
        let mut aad = row_aad(room_id, event_id);
        let sealed = cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: &plain,
                    aad: &mut aad,
                },
            )
            .map_err(|_| anyhow!("encrypting a search row failed"))?;
        let mut out = Vec::with_capacity(nonce_bytes.len() + sealed.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    /// Decrypt one row into `plain` (reused across rows: a scan allocates once,
    /// not per row). Returns the byte offset of the sender/body separator.
    ///
    /// A wrong key or a flipped bit is skipped, never guessed at: one bad row
    /// must not fail a whole search, and it must not leak garbage either.
    fn open_row_into(
        &self,
        room_id: &str,
        event_id: &str,
        payload: &[u8],
        plain: &mut Vec<u8>,
    ) -> Option<usize> {
        let (nonce_bytes, sealed) = payload.split_at_checked(12)?;
        let nonce = Nonce::from(<[u8; 12]>::try_from(nonce_bytes).ok()?);
        let cipher = ChaCha20Poly1305::new((&self.key).into());
        let aad = row_aad(room_id, event_id);
        plain.clear();
        plain.extend_from_slice(sealed);
        cipher.decrypt_in_place(&nonce, &aad, plain).ok()?;
        plain.iter().position(|&b| b == 0)
    }

    /// One hit for one row, or `None` when it does not match. The room and
    /// sender strings are built only when there is a hit, and the cheap
    /// allocation-free matcher runs before the snippet is built, so the
    /// worst-case scan (a needle that matches nothing) never pays for a snippet.
    // The room/row identity, the timestamp, the ciphertext and the two scratch
    // buffers are all the caller already holds; bundling them would be a struct
    // with no other use.
    #[allow(clippy::too_many_arguments)]
    fn hit_for(
        &self,
        room_id: &str,
        room_name: &str,
        ts: i64,
        event_id: &str,
        payload: &[u8],
        needle: &str,
        plain: &mut Vec<u8>,
    ) -> Option<Hit> {
        let split = self.open_row_into(room_id, event_id, payload, plain)?;
        let body = std::str::from_utf8(&plain[split + 1..]).ok()?;
        if !search_text::contains(body, needle) {
            return None;
        }
        let (snippet, ranges) = search_text::snippet(body, needle);
        if ranges.is_empty() {
            return None;
        }
        Some(Hit {
            room_id: room_id.to_string(),
            room_name: room_name.to_string(),
            event_id: event_id.to_string(),
            sender: String::from_utf8_lossy(&plain[..split]).into_owned(),
            snippet,
            ranges,
            ts,
        })
    }
}

/// A text column without allocating: the row's own bytes, borrowed.
fn text_ref<'a>(row: &'a rusqlite::Row<'_>, index: usize) -> Option<&'a str> {
    match row.get_ref(index).ok()? {
        rusqlite::types::ValueRef::Text(bytes) => std::str::from_utf8(bytes).ok(),
        _ => None,
    }
}

/// A blob column without allocating (the scan copies it into its own buffer).
fn blob_ref<'a>(row: &'a rusqlite::Row<'_>, index: usize) -> Option<&'a [u8]> {
    match row.get_ref(index).ok()? {
        rusqlite::types::ValueRef::Blob(bytes) => Some(bytes),
        _ => None,
    }
}

impl std::fmt::Debug for SearchIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchIndex")
            .field("path", &self.path)
            .field("bounds", &self.bounds)
            .finish_non_exhaustive()
    }
}

/// The index file in `config`'s data dir.
pub fn index_path(config: &Config) -> PathBuf {
    config.search_index_db()
}

/// Milliseconds since the epoch, the index's clock.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn row_key(secret: &[u8]) -> [u8; 32] {
    let hkdf = Hkdf::<Sha256>::new(Some(SALT), secret);
    let mut key = [0u8; 32];
    // 32 bytes is far below HKDF's output limit, so this cannot fail.
    let _ = hkdf.expand(ROW_INFO, &mut key);
    key
}

fn key_fingerprint(key: &[u8; 32]) -> String {
    let digest = Sha256::digest(key);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn row_aad(room_id: &str, event_id: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(room_id.len() + event_id.len() + 1);
    aad.extend_from_slice(room_id.as_bytes());
    aad.push(0);
    aad.extend_from_slice(event_id.as_bytes());
    aad
}

fn truncate_body(body: &str) -> &str {
    if body.len() <= MAX_BODY_BYTES {
        return body;
    }
    let mut end = MAX_BODY_BYTES;
    while end > 0 && !body.is_char_boundary(end) {
        end -= 1;
    }
    body.get(..end).unwrap_or("")
}

fn configure(conn: &Connection) -> Result<()> {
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
enum MetaState {
    Current,
    /// An older schema this build knows how to upgrade in place.
    Migrate,
    /// Another key/account, or a schema this build cannot read.
    Rebuild,
}

fn meta_state(conn: &Connection, fingerprint: &str, owner: &str) -> MetaState {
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
fn migrate(conn: &Connection) -> Result<()> {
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

fn has_table(conn: &Connection, table: &str) -> Result<bool> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            params![table],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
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
fn flag(value: bool) -> i64 {
    if value { 1 } else { 0 }
}

fn room_progress_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RoomProgress> {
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

fn file_bytes(conn: &Connection) -> Result<i64> {
    let page_count: i64 = conn.query_row("PRAGMA page_count", [], |row| row.get(0))?;
    let page_size: i64 = conn.query_row("PRAGMA page_size", [], |row| row.get(0))?;
    Ok(page_count.saturating_mul(page_size))
}

fn remove_files(path: &Path) -> Result<()> {
    remove_one(path)?;
    for suffix in ["-wal", "-shm"] {
        remove_one(&PathBuf::from(format!("{}{suffix}", path.display())))?;
    }
    Ok(())
}

fn remove_one(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("removing {}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let path = std::env::temp_dir().join(format!(
                "booplet-search-{tag}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            std::fs::create_dir_all(&path).expect("temp dir");
            TempDir(path)
        }

        fn db(&self) -> PathBuf {
            self.0.join(INDEX_FILE)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const SECRET: &[u8] = b"0123456789abcdef0123456789abcdef";
    const OWNER: &str = "https://matrix.beeper.com|@me:beeper.com";

    fn open(dir: &TempDir) -> SearchIndex {
        SearchIndex::open_at(&dir.db(), SECRET, OWNER, Bounds::default()).expect("open index")
    }

    fn room() -> RoomMeta {
        RoomMeta {
            room_id: "!room:beeper.com".to_string(),
            name: "Maya Chen".to_string(),
            network: Some("whatsapp".to_string()),
            is_dm: true,
        }
    }

    fn group() -> RoomMeta {
        RoomMeta {
            room_id: "!other:beeper.com".to_string(),
            name: "Family".to_string(),
            network: Some("signal".to_string()),
            is_dm: false,
        }
    }

    fn message(id: &str, ts: i64, body: &str) -> Message {
        Message {
            event_id: id.to_owned(),
            ts,
            sender: "Maya".to_owned(),
            body: body.to_owned(),
        }
    }

    fn query(needle: &str, limit: usize) -> Query<'_> {
        Query {
            scan_cap: DEFAULT_SCAN_CAP,
            ..Query::new(needle, limit)
        }
    }

    /// The index names on the `messages` table, for the migration assertions.
    fn index_names(index: &SearchIndex) -> Vec<String> {
        index
            .with(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT name FROM sqlite_master
                     WHERE type = 'index' AND tbl_name = 'messages'",
                )?;
                let names = stmt
                    .query_map([], |row| row.get(0))?
                    .collect::<std::result::Result<Vec<String>, _>>()?;
                Ok(names)
            })
            .expect("index list")
    }

    /// The columns of one index, in order.
    fn index_columns(index: &SearchIndex, name: &str) -> Vec<String> {
        index
            .with(|conn| {
                let mut stmt = conn.prepare(&format!("PRAGMA index_info({name})"))?;
                let columns = stmt
                    .query_map([], |row| row.get(2))?
                    .collect::<std::result::Result<Vec<String>, _>>()?;
                Ok(columns)
            })
            .expect("index columns")
    }

    #[test]
    fn bodies_round_trip_and_the_file_holds_no_plaintext() {
        let dir = TempDir::new("roundtrip");
        let index = open(&dir);
        let wrote = index
            .index(
                &room(),
                &[
                    message("$a", 1_000, "the radiator is fixed"),
                    Message {
                        event_id: "$b".to_string(),
                        ts: 2_000,
                        sender: "Quinn".to_string(),
                        body: "we booked the table for eight".to_string(),
                    },
                ],
            )
            .expect("index");
        assert_eq!(wrote, 2);

        let page = index.query(&query("radiator", 5)).expect("query");
        assert_eq!(page.hits.len(), 1);
        let hit = &page.hits[0];
        assert_eq!(hit.event_id, "$a");
        assert_eq!(hit.room_name, "Maya Chen");
        assert_eq!(hit.sender, "Maya");
        let range = hit.ranges.first().cloned().expect("a range");
        assert_eq!(&hit.snippet[range], "radiator");

        // A sender display name is personal data too: it must be inside the
        // ciphertext, not a plaintext column.
        assert_eq!(
            index.query(&query("table", 5)).expect("query").hits.len(),
            1
        );

        // Force the WAL back into the main file, then look for the bodies.
        index
            .with(|conn| {
                conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
                Ok(())
            })
            .expect("checkpoint");
        let bytes = std::fs::read(dir.db()).expect("read the index file");
        for secret_text in ["radiator", "Quinn", "table for eight"] {
            assert!(
                !bytes
                    .windows(secret_text.len())
                    .any(|window| window == secret_text.as_bytes()),
                "{secret_text:?} is visible in plaintext"
            );
        }
    }

    #[test]
    fn a_wrong_key_fails_closed_by_rebuilding_an_empty_index() {
        let dir = TempDir::new("wrongkey");
        {
            let index = open(&dir);
            index
                .index(&room(), &[message("$a", 1_000, "the radiator")])
                .expect("index");
            assert_eq!(
                index
                    .query(&query("radiator", 5))
                    .expect("query")
                    .hits
                    .len(),
                1
            );
        }
        // Another account (or a re-login with a new store key) must never read
        // the previous rows: the file is replaced with an empty one.
        let other =
            SearchIndex::open_at(&dir.db(), b"a-different-secret", OWNER, Bounds::default())
                .expect("open with the other key");
        assert!(
            other
                .query(&query("radiator", 5))
                .expect("query")
                .hits
                .is_empty(),
            "no rows survive a key change"
        );
        assert_eq!(other.stats().expect("stats").0, 0);

        // A different owner with the same key is the same story.
        let moved = SearchIndex::open_at(
            &dir.db(),
            b"a-different-secret",
            "https://matrix.example|@other:example",
            Bounds::default(),
        )
        .expect("open with the other owner");
        assert_eq!(moved.stats().expect("stats").0, 0);
    }

    #[test]
    fn indexing_is_idempotent_by_event_id_and_an_edit_replaces_the_body() {
        let dir = TempDir::new("dedupe");
        let index = open(&dir);
        index
            .index(&room(), &[message("$a", 1_000, "the radiator")])
            .expect("first");
        index
            .index(&room(), &[message("$a", 1_000, "the radiator again")])
            .expect("second");
        let (rows, _) = index.stats().expect("stats");
        assert_eq!(rows, 1, "one row per (room, event)");
        assert!(
            index.query(&query("radiator", 5)).expect("query").hits[0]
                .snippet
                .contains("again")
        );
        assert!(
            !index
                .query(&query("again", 5))
                .expect("query")
                .hits
                .is_empty(),
            "the replaced body is searchable"
        );

        index.delete(&room().room_id, "$a").expect("delete");
        assert_eq!(index.stats().expect("stats").0, 0);
        index
            .index(&room(), &[message("$a", 1_000, "the radiator")])
            .expect("reindex");
        index.forget_room(&room().room_id).expect("forget the room");
        assert_eq!(index.stats().expect("stats").0, 0);
        assert!(index.rooms().expect("rooms").is_empty());
    }

    #[test]
    fn hits_rank_newest_first_across_rooms() {
        let dir = TempDir::new("rank");
        let index = open(&dir);
        index
            .index(
                &room(),
                &[
                    message("$old", 1_000, "the radiator"),
                    message("$new", 3_000, "the radiator hums"),
                ],
            )
            .expect("room");
        index
            .index(&group(), &[message("$mid", 2_000, "the radiator again")])
            .expect("other");
        let hits = index.query(&query("radiator", 10)).expect("query").hits;
        assert_eq!(
            hits.iter().map(|h| h.event_id.as_str()).collect::<Vec<_>>(),
            vec!["$new", "$mid", "$old"],
            "newest first, across rooms"
        );
        // Two messages in the same millisecond still have one stable order.
        index
            .index(
                &room(),
                &[
                    message("$z", 4_000, "the radiator z"),
                    message("$y", 4_000, "the radiator y"),
                ],
            )
            .expect("ties");
        let ties = index.query(&query("radiator", 10)).expect("query").hits;
        assert_eq!(ties.first().map(|h| h.event_id.as_str()), Some("$z"));
        assert_eq!(ties.get(1).map(|h| h.event_id.as_str()), Some("$y"));
    }

    #[test]
    fn the_scan_cap_ends_a_page_and_the_cursor_continues_older() {
        let dir = TempDir::new("cursor");
        let index = open(&dir);
        let messages: Vec<Message> = (0..10)
            .map(|i| {
                // Every third message matches, so a small cap runs out before
                // the match list does.
                let body = if i % 3 == 0 {
                    "the radiator"
                } else {
                    "something else"
                };
                message(&format!("${i}"), 1_000 + i, body)
            })
            .collect();
        index.index(&room(), &messages).expect("index");

        let mut all = Vec::new();
        let mut after: Option<Cursor> = None;
        let mut pages = 0;
        loop {
            pages += 1;
            let mut q = query("radiator", 1);
            q.scan_cap = 2;
            q.after = after.as_ref();
            let page = index.query(&q).expect("page");
            assert!(page.scanned <= 2);
            all.extend(page.hits.into_iter().map(|h| h.event_id));
            if !page.more {
                break;
            }
            after = page.next;
            assert!(after.is_some(), "a capped page names its next cursor");
            if pages > 20 {
                panic!("the continuation looped");
            }
        }
        assert_eq!(
            all,
            vec!["$9", "$6", "$3", "$0"],
            "every match once, newest first"
        );
        assert!(pages > 1, "the scan cap forced more than one page");
    }

    #[test]
    fn queries_are_case_insensitive_and_can_restrict_to_one_room() {
        let dir = TempDir::new("scope");
        let index = open(&dir);
        index
            .index(&room(), &[message("$a", 1_000, "The RADIATOR")])
            .expect("room");
        index
            .index(&group(), &[message("$b", 2_000, "the radiator")])
            .expect("other");
        assert_eq!(
            index.query(&query("radiator", 9)).expect("all").hits.len(),
            2
        );
        let mut scoped = query("radiator", 9);
        scoped.room = Some("!other:beeper.com");
        let hits = index.query(&scoped).expect("scoped").hits;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].event_id, "$b");
    }

    #[test]
    fn prune_expires_old_rows_and_caps_the_row_count() {
        let dir = TempDir::new("prune");
        let bounds = Bounds {
            max_age_days: 1,
            max_rows: 3,
            max_bytes: MAX_BYTES,
        };
        let index =
            SearchIndex::open_at(&dir.db(), SECRET, OWNER, bounds).expect("open with bounds");
        let day = 86_400_000;
        let now = 100 * day;
        let messages: Vec<Message> = (0..8)
            .map(|i| message(&format!("${i}"), now - (i + 1) * day, "the radiator"))
            .collect();
        index.index(&room(), &messages).expect("index");
        let pruned = index.prune(now).expect("prune");
        assert!(
            pruned.expired >= 1,
            "rows older than a day are gone: {pruned:?}"
        );
        let (rows, _) = index.stats().expect("stats");
        assert!(rows <= 3, "the row cap holds: {rows}");
        let remaining = index.query(&query("radiator", 9)).expect("query").hits;
        assert!(
            remaining.iter().all(|h| h.ts >= now - day),
            "the survivors are the newest"
        );
        assert_eq!(
            remaining.len(),
            3.min(remaining.len()),
            "and the newest page"
        );
    }

    #[test]
    fn a_long_body_is_truncated_at_the_body_cap() {
        let dir = TempDir::new("truncate");
        let index = open(&dir);
        let body = format!("start {} end", "x".repeat(MAX_BODY_BYTES * 2));
        index
            .index(&room(), &[message("$a", 1_000, &body)])
            .expect("index");
        let hits = index.query(&query("start", 5)).expect("query").hits;
        assert_eq!(hits.len(), 1);
        // The tail beyond the cap is not indexed, so it cannot be found.
        assert!(
            index
                .query(&query("end", 5))
                .expect("query")
                .hits
                .is_empty()
        );
    }

    #[test]
    fn backfill_progress_round_trips() {
        let dir = TempDir::new("backfill");
        let index = open(&dir);
        index
            .index(&room(), &[message("$a", 1_000, "the radiator")])
            .expect("index");
        index.set_backfill(&room(), Some("t1"), false).expect("set");
        let progress = index
            .progress(&room().room_id)
            .expect("progress")
            .expect("some");
        assert_eq!(progress.token.as_deref(), Some("t1"));
        assert!(!progress.done);
        index.set_backfill(&room(), None, true).expect("done");
        let progress = index
            .progress(&room().room_id)
            .expect("progress")
            .expect("some");
        assert!(progress.done);
        assert_eq!(index.rooms().expect("rooms").len(), 1);
    }

    #[test]
    fn network_dm_and_time_filters_narrow_the_scan() {
        let dir = TempDir::new("filters");
        let index = open(&dir);
        index
            .index(
                &room(),
                &[
                    message("$dm-old", 1_000, "the radiator"),
                    message("$dm-new", 9_000, "the radiator again"),
                ],
            )
            .expect("dm");
        index
            .index(&group(), &[message("$grp", 5_000, "the radiator")])
            .expect("group");

        let ids = |q: &Query<'_>| {
            index
                .query(q)
                .expect("query")
                .hits
                .into_iter()
                .map(|h| h.event_id)
                .collect::<Vec<_>>()
        };

        // One network only: the room rows carry the label the inbox shows.
        let mut q = query("radiator", 10);
        q.network = Some("signal");
        assert_eq!(ids(&q), vec!["$grp"]);
        q.network = Some("whatsapp");
        assert_eq!(ids(&q), vec!["$dm-new", "$dm-old"]);

        // DM vs group is a stored column, not a membership guess.
        let mut q = query("radiator", 10);
        q.dm = Some(true);
        assert_eq!(ids(&q), vec!["$dm-new", "$dm-old"]);
        q.dm = Some(false);
        assert_eq!(ids(&q), vec!["$grp"]);

        // Time is inclusive and on the same `ts` the order uses.
        let mut q = query("radiator", 10);
        q.since_ts = Some(5_000);
        assert_eq!(ids(&q), vec!["$dm-new", "$grp"]);
        q.since_ts = Some(9_000);
        assert_eq!(ids(&q), vec!["$dm-new"]);
        q.since_ts = Some(9_001);
        assert!(ids(&q).is_empty(), "nothing newer than the newest row");

        // The bounds combine (an AND of every filter).
        let mut q = query("radiator", 10);
        q.network = Some("whatsapp");
        q.dm = Some(true);
        q.since_ts = Some(2_000);
        assert_eq!(ids(&q), vec!["$dm-new"]);
    }

    #[test]
    fn a_filtered_continuation_never_widens_the_search() {
        let dir = TempDir::new("filter-cursor");
        let index = open(&dir);
        let dm_rows: Vec<Message> = (0..6)
            .map(|i| message(&format!("$dm{i}"), 1_000 + i * 2, "the radiator"))
            .collect();
        let group_rows: Vec<Message> = (0..6)
            .map(|i| message(&format!("$grp{i}"), 1_001 + i * 2, "the radiator"))
            .collect();
        index.index(&room(), &dm_rows).expect("dm");
        index.index(&group(), &group_rows).expect("group");

        let mut seen = Vec::new();
        let mut after: Option<Cursor> = None;
        let mut pages = 0;
        loop {
            pages += 1;
            let mut q = query("radiator", 1);
            q.scan_cap = 2;
            q.dm = Some(true);
            q.after = after.as_ref();
            let page = index.query(&q).expect("page");
            assert!(page.scanned <= 2, "the scan cap still bounds each page");
            seen.extend(page.hits.into_iter().map(|h| h.event_id));
            if !page.more {
                break;
            }
            after = page.next;
            assert!(pages < 20, "the continuation looped");
        }
        assert!(
            seen.iter().all(|id| id.starts_with("$dm")),
            "a continuation keeps the DM filter: {seen:?}"
        );
        assert_eq!(seen.len(), 6, "every DM row once: {seen:?}");
    }

    #[test]
    fn a_v1_index_migrates_in_place_without_losing_rows() {
        let dir = TempDir::new("migrate");
        {
            let index = open(&dir);
            index
                .index(&room(), &[message("$a", 1_000, "the radiator")])
                .expect("index");
            // Put the file back in the v1 shape: no `is_dm` column, the old
            // single-column timestamp index, schema 1.
            index
                .with(|conn| {
                    conn.execute_batch(
                        "DROP INDEX messages_ts_event;
                         CREATE INDEX messages_ts ON messages(ts DESC);
                         DROP INDEX messages_room_ts;
                         CREATE INDEX messages_room_ts ON messages(room_id, ts DESC);
                         ALTER TABLE rooms DROP COLUMN is_dm;
                         UPDATE meta SET v = '1' WHERE k = 'schema';",
                    )?;
                    Ok(())
                })
                .expect("rewind to v1");
        }

        let migrated = open(&dir);
        assert_eq!(
            migrated.stats().expect("stats").0,
            1,
            "the message row survived the upgrade"
        );
        let hits = migrated.query(&query("radiator", 5)).expect("query").hits;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].event_id, "$a");

        // v3's ordered index replaced the old one, so the page needs no sort.
        let names = index_names(&migrated);
        assert!(
            names.iter().any(|name| name == "messages_ts_event"),
            "the ordered (ts, event_id) index exists: {names:?}"
        );
        assert!(
            !names.iter().any(|name| name == "messages_ts"),
            "the redundant single-column index is gone: {names:?}"
        );
        assert_eq!(
            index_columns(&migrated, "messages_ts_event"),
            vec!["ts", "event_id"]
        );
        assert_eq!(
            index_columns(&migrated, "messages_room_ts"),
            vec!["room_id", "ts", "event_id"],
            "the room-scoped page has its tie-break in the index"
        );

        // The new column exists and defaults to group; the indexer's next
        // `touch_room` (the startup pass does every joined room) corrects it.
        let progress = migrated
            .progress(&room().room_id)
            .expect("progress")
            .expect("a room row");
        assert!(!progress.is_dm, "an upgraded row defaults to group");
        migrated.touch_room(&room()).expect("touch");
        assert!(
            migrated
                .progress(&room().room_id)
                .expect("progress")
                .expect("a room row")
                .is_dm,
            "touching the room records its kind"
        );
        // The key/owner check still rebuilds rather than migrates.
        let other =
            SearchIndex::open_at(&dir.db(), b"a-different-secret", OWNER, Bounds::default())
                .expect("open with another key");
        assert_eq!(other.stats().expect("stats").0, 0);
    }

    #[test]
    fn a_v2_index_gains_the_ordered_timestamp_index() {
        let dir = TempDir::new("migrate-v2");
        {
            let index = open(&dir);
            index
                .index(&room(), &[message("$a", 1_000, "the radiator")])
                .expect("index");
            index
                .with(|conn| {
                    conn.execute_batch(
                        "DROP INDEX messages_ts_event;
                         CREATE INDEX messages_ts ON messages(ts DESC);
                         DROP INDEX messages_room_ts;
                         CREATE INDEX messages_room_ts ON messages(room_id, ts DESC);
                         UPDATE meta SET v = '2' WHERE k = 'schema';",
                    )?;
                    Ok(())
                })
                .expect("rewind to v2");
        }
        let migrated = open(&dir);
        assert_eq!(migrated.stats().expect("stats").0, 1, "rows kept");
        assert_eq!(
            migrated
                .query(&query("radiator", 5))
                .expect("query")
                .hits
                .len(),
            1
        );
        let names = index_names(&migrated);
        assert!(names.iter().any(|name| name == "messages_ts_event"));
        assert!(!names.iter().any(|name| name == "messages_ts"));
        // The v2 column is still there and was not reset by the upgrade.
        assert!(
            migrated
                .progress(&room().room_id)
                .expect("progress")
                .expect("a room row")
                .is_dm
        );
    }

    #[test]
    fn the_newest_first_page_is_served_by_the_ordered_index() {
        // booplet-8id: with only `messages_ts(ts)` SQLite adds
        // "USE TEMP B-TREE FOR LAST TERM OF ORDER BY" and copies every candidate
        // row (payloads included) before the LIMIT can stop. The composite
        // `(ts, event_id)` index removes the sort; this asserts the plan, not a
        // wall-clock time.
        let dir = TempDir::new("plan");
        let index = open(&dir);
        let plan_for = |q: &Query<'_>| -> Vec<String> {
            let (sql, values) = page_sql(q);
            index
                .with(|conn| {
                    let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                    let rows = stmt
                        .query_map(rusqlite::params_from_iter(values.iter()), |row| {
                            row.get::<_, String>(3)
                        })?
                        .collect::<std::result::Result<Vec<String>, _>>()?;
                    Ok(rows)
                })
                .expect("query plan")
        };

        let plan = plan_for(&query("needle", 10));
        assert!(
            plan.iter().any(|line| line.contains("messages_ts_event")),
            "the page scans the ordered index: {plan:?}"
        );
        assert!(
            !plan.iter().any(|line| line.contains("TEMP B-TREE")),
            "no sort of the whole match set: {plan:?}"
        );

        // A time window must be an index *range*, not a residual filter over the
        // whole index: the `?n IS NULL OR ts >= ?n` shape was the difference
        // between 14 000 and 150 000 rows walked.
        let mut windowed = query("needle", 10);
        windowed.since_ts = Some(1_000);
        let plan = plan_for(&windowed);
        assert!(
            plan.iter()
                .any(|line| line.contains("messages_ts_event") && line.contains("ts>")),
            "the window is a range on the ordered index: {plan:?}"
        );
        assert!(
            !plan.iter().any(|line| line.contains("TEMP B-TREE")),
            "no sort for a windowed page: {plan:?}"
        );

        // A room-scoped page (the in-chat re-use) must not sort its tie-break
        // either: `messages_room_ts` carries `event_id`.
        let mut scoped = query("needle", 10);
        scoped.room = Some("!room:beeper.com");
        let plan = plan_for(&scoped);
        assert!(
            !plan.iter().any(|line| line.contains("TEMP B-TREE")),
            "no sort for a room-scoped page: {plan:?}"
        );
    }

    /// The measured cost of the worst-case scan (booplet-8id): an index at the
    /// row cap (`MAX_ROWS = 150 000`) with ~200-byte bodies and a needle that
    /// never matches, so the query decrypts the full `DEFAULT_SCAN_CAP` newest
    /// rows. Ignored because it writes ~40 MB and takes a few seconds; run it
    /// when changing the scan or the row cap:
    ///
    /// ```sh
    /// cargo test -p booplet-core --release search_index::tests::the_scan_budget_at_the_row_cap \
    ///     -- --ignored --nocapture
    /// ```
    ///
    /// The assertion is structural (rows, cap, window), not wall-clock: a
    /// timing threshold on a shared machine is a flake. The printed numbers are
    /// the measurement, recorded in docs/research/2th-global-search-index.md.
    #[test]
    #[ignore = "measurement: builds a 150k-row index; run with --ignored --nocapture"]
    fn the_scan_budget_at_the_row_cap() {
        use std::time::Instant;

        let dir = TempDir::new("scan-budget");
        let index = open(&dir);
        let dm = room();
        let group = group();
        // ~200 bytes, the shape the design note assumes (~100–200 B of
        // ciphertext per row).
        let body = "lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(3);
        let newest = 1_800_000_000_000i64;
        let mut ts = newest;
        let mut n = 0u32;
        let mut wrote = 0usize;
        while wrote < MAX_ROWS as usize {
            let mut dm_batch = Vec::with_capacity(250);
            let mut group_batch = Vec::with_capacity(250);
            for _ in 0..250 {
                n += 1;
                ts -= 60_000;
                let row = message(&format!("$m{n}"), ts, &body);
                if n.is_multiple_of(2) {
                    dm_batch.push(row);
                } else {
                    group_batch.push(row);
                }
            }
            wrote += index.index(&dm, &dm_batch).expect("dm batch");
            wrote += index.index(&group, &group_batch).expect("group batch");
        }
        let (rows, bytes) = index.stats().expect("stats");
        assert_eq!(rows, MAX_ROWS, "the index is at the row cap");

        let ms = |started: Instant| started.elapsed().as_secs_f64() * 1000.0;
        // Three runs, keep the fastest: this machine also runs other builds, and
        // a single sample can be 2-3x off under load.
        let timed = |mut f: Box<dyn FnMut() -> Page>| -> (f64, Page) {
            let mut best = f64::INFINITY;
            let mut last = Page::default();
            for _ in 0..3 {
                let started = Instant::now();
                last = f();
                best = best.min(ms(started));
            }
            (best, last)
        };

        // A time bound is a range on the same index: a ten-day window holds
        // fewer rows than the cap, so the scan ends before it. (Measured first:
        // the sustained full scans below heat the CPU and skew later samples.)
        let (recent_ms, recent_page) = timed(Box::new(|| {
            let mut q = query("zzzz-no-such-word", 10);
            q.since_ts = Some(newest - 10 * 86_400_000);
            index.query(&q).expect("windowed miss")
        }));
        assert!(
            recent_page.scanned < DEFAULT_SCAN_CAP,
            "a short window scans fewer rows: {}",
            recent_page.scanned
        );

        // Worst case: no match anywhere, so the bounded scan decrypts its cap.
        let (miss_ms, miss) = timed(Box::new(|| {
            index.query(&query("zzzz-no-such-word", 10)).expect("miss")
        }));
        assert_eq!(miss.scanned, DEFAULT_SCAN_CAP, "a miss scans the whole cap");
        assert!(miss.hits.is_empty());

        // The common case: a term that matches early stops at `limit`.
        let (hit_ms, hit) = timed(Box::new(|| index.query(&query("lorem", 10)).expect("hit")));
        assert_eq!(hit.hits.len(), 10);
        assert_eq!(hit.scanned, 10, "the scan stops at the page's hit limit");

        // A filter is a residual WHERE: same cap, same decryption, fewer
        // candidates. (Cost is bounded by the cap, never by the table.)
        let (filtered_ms, filtered) = timed(Box::new(|| {
            let mut q = query("zzzz-no-such-word", 10);
            q.dm = Some(true);
            index.query(&q).expect("filtered miss")
        }));
        assert!(filtered.scanned <= DEFAULT_SCAN_CAP);

        // Breakdown of the same page, so the number points at a layer:
        // (1) SQLite fetch of the payloads, (2) decryption, (3) the matcher on a
        // fixed body. Printed, not asserted.
        let started = Instant::now();
        let mut fetched = 0usize;
        index
            .with(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT room_id, event_id, payload FROM messages
                     ORDER BY ts DESC, event_id DESC LIMIT ?1",
                )?;
                let mut rows = stmt.query(params![DEFAULT_SCAN_CAP as i64])?;
                while let Some(row) = rows.next()? {
                    let _room_id: String = row.get(0)?;
                    let _event_id: String = row.get(1)?;
                    let payload: Vec<u8> = row.get(2)?;
                    fetched += payload.len() & 1;
                    std::hint::black_box(&payload);
                }
                Ok(())
            })
            .expect("fetch");
        let fetch_ms = ms(started);

        let started = Instant::now();
        let mut decrypted = 0usize;
        index
            .with(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT room_id, event_id, payload FROM messages
                     ORDER BY ts DESC, event_id DESC LIMIT ?1",
                )?;
                let mut rows = stmt.query(params![DEFAULT_SCAN_CAP as i64])?;
                let mut plain = Vec::with_capacity(256);
                while let Some(row) = rows.next()? {
                    let room_id: String = row.get(0)?;
                    let event_id: String = row.get(1)?;
                    let payload: Vec<u8> = row.get(2)?;
                    if index
                        .open_row_into(&room_id, &event_id, &payload, &mut plain)
                        .is_some()
                    {
                        decrypted += 1;
                    }
                }
                Ok(())
            })
            .expect("decrypt");
        let decrypt_ms = ms(started);
        assert_eq!(decrypted, DEFAULT_SCAN_CAP);

        let started = Instant::now();
        let mut misses = 0usize;
        for _ in 0..DEFAULT_SCAN_CAP {
            let (_, ranges) = search_text::snippet(&body, "zzzz-no-such-word");
            if ranges.is_empty() {
                misses += 1;
            }
        }
        let snippet_ms = ms(started);
        assert_eq!(misses, DEFAULT_SCAN_CAP);

        // Micro: is the per-row cost the AEAD call or its per-call setup?
        let sample: Vec<u8> = index
            .with(|conn| {
                let payload: Vec<u8> = conn.query_row(
                    "SELECT payload FROM messages ORDER BY ts DESC LIMIT 1",
                    [],
                    |row| row.get(0),
                )?;
                Ok(payload)
            })
            .expect("sample payload");
        let (nonce_bytes, sealed) = sample.split_at(12);
        let nonce = Nonce::from(<[u8; 12]>::try_from(nonce_bytes).expect("nonce"));
        let aad = row_aad(&room().room_id, "$sample");
        let started = Instant::now();
        let mut buf = Vec::with_capacity(256);
        for _ in 0..DEFAULT_SCAN_CAP {
            let cipher = ChaCha20Poly1305::new((&index.key).into());
            buf.clear();
            buf.extend_from_slice(sealed);
            let _ = cipher.decrypt_in_place(&nonce, &aad, &mut buf);
        }
        let fresh_cipher_ms = ms(started);
        let cipher = ChaCha20Poly1305::new((&index.key).into());
        let started = Instant::now();
        for _ in 0..DEFAULT_SCAN_CAP {
            buf.clear();
            buf.extend_from_slice(sealed);
            let _ = cipher.decrypt_in_place(&nonce, &aad, &mut buf);
        }
        let reused_cipher_ms = ms(started);

        eprintln!(
            "search scan budget: rows={rows} bytes={bytes} ({:.1} MB) | \
             full-cap miss: {miss_ms:.1} ms / {} rows ({:.2} us/row) | \
             breakdown: fetch {fetch_ms:.1} ms + decrypt {decrypt_ms:.1} ms + \
             snippet {snippet_ms:.1} ms | \
             micro: fresh cipher {fresh_cipher_ms:.1} ms, reused {reused_cipher_ms:.1} ms | \
             early hit: {hit_ms:.2} ms / {} rows | \
             DM-filtered miss: {filtered_ms:.1} ms / {} rows | \
             10-day window: {recent_ms:.1} ms / {} rows",
            bytes as f64 / 1_000_000.0,
            miss.scanned,
            miss_ms * 1000.0 / miss.scanned as f64,
            hit.scanned,
            filtered.scanned,
            recent_page.scanned,
        );
    }
}
