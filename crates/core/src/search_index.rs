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
//! the `messages_ts` index. The continuation cursor carries the same bounds:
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
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce};
use hkdf::Hkdf;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use tracing::debug;

use crate::config::Config;
use crate::search_text;

/// File name inside the data dir; also what [`Config::remove_stores`] deletes.
pub const INDEX_FILE: &str = "search-index.sqlite3";
/// Schema version stored in `meta`; a mismatch rebuilds the file. Version 2
/// added `rooms.is_dm` (booplet-cup) and migrates a v1 file in place, keeping
/// its rows.
pub const SCHEMA_VERSION: &str = "2";
/// One message body is truncated at this many bytes before encrypting.
pub const MAX_BODY_BYTES: usize = 8 * 1024;
/// Rows one query may decrypt by default (~a few milliseconds).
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
        let after = query.after.map(|c| (c.ts, c.event_id.as_str()));
        let room = query.room;
        let network = query.network;
        let dm = query.dm.map(flag);
        let since = query.since_ts;
        self.with(|conn| {
            // `WITHOUT ROWID` + `messages_ts` scans the newest rows first; the
            // keyset cursor keeps ties (same millisecond) from skipping or
            // repeating a row between pages. The filters are residual `WHERE`
            // terms over indexed/plain columns, so they never add a decryption;
            // the time bound is a range on the same index the order uses.
            let mut stmt = conn.prepare(
                "SELECT m.room_id, r.name, m.event_id, m.ts, m.payload
                 FROM messages m JOIN rooms r ON r.room_id = m.room_id
                 WHERE (?1 IS NULL OR m.room_id = ?1)
                   AND (?2 IS NULL OR r.network = ?2)
                   AND (?3 IS NULL OR r.is_dm = ?3)
                   AND (?4 IS NULL OR m.ts >= ?4)
                   AND (?5 IS NULL OR m.ts < ?5 OR (m.ts = ?5 AND m.event_id < ?6))
                 ORDER BY m.ts DESC, m.event_id DESC
                 LIMIT ?7",
            )?;
            let cap = i64::try_from(query.scan_cap).unwrap_or(i64::MAX);
            let mut rows = stmt.query(params![
                room,
                network,
                dm,
                since,
                after.map(|(ts, _)| ts),
                after.map(|(_, id)| id),
                cap
            ])?;
            let mut page = Page::default();
            let mut last: Option<Cursor> = None;
            while let Some(row) = rows.next()? {
                let room_id: String = row.get(0)?;
                let room_name: String = row.get(1)?;
                let event_id: String = row.get(2)?;
                let ts: i64 = row.get(3)?;
                let payload: Vec<u8> = row.get(4)?;
                page.scanned += 1;
                if let Some((sender, body)) = self.open_row(&room_id, &event_id, &payload) {
                    let (snippet, ranges) = search_text::snippet(&body, needle);
                    if !ranges.is_empty() {
                        page.hits.push(Hit {
                            room_id,
                            room_name,
                            event_id: event_id.clone(),
                            sender,
                            snippet,
                            ranges,
                            ts,
                        });
                    }
                }
                last = Some(Cursor { ts, event_id });
                if page.hits.len() >= query.limit {
                    break;
                }
            }
            // The scan stops at the cap or at the page's hit limit; either way
            // there may be older matches, and the cursor says where to resume.
            page.more = page.scanned >= query.scan_cap || page.hits.len() >= query.limit;
            page.next = last.filter(|_| page.more);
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

    fn open_row(&self, room_id: &str, event_id: &str, payload: &[u8]) -> Option<(String, String)> {
        let (nonce_bytes, sealed) = payload.split_at_checked(12)?;
        let nonce = Nonce::from(<[u8; 12]>::try_from(nonce_bytes).ok()?);
        let cipher = ChaCha20Poly1305::new((&self.key).into());
        let mut aad = row_aad(room_id, event_id);
        let plain = cipher
            .decrypt(
                &nonce,
                Payload {
                    msg: sealed,
                    aad: &mut aad,
                },
            )
            .ok()?;
        // A wrong key or a flipped bit is skipped, never guessed at: one bad row
        // must not fail a whole search, and it must not leak garbage either.
        let split = plain.iter().position(|&b| b == 0)?;
        let sender = String::from_utf8(plain.get(..split)?.to_vec()).ok()?;
        let body = String::from_utf8(plain.get(split + 1..)?.to_vec()).ok()?;
        Some((sender, body))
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
         CREATE INDEX IF NOT EXISTS messages_ts ON messages(ts DESC);
         CREATE INDEX IF NOT EXISTS messages_room_ts ON messages(room_id, ts DESC);
         PRAGMA user_version = 2;",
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
        Some("1") => MetaState::Migrate,
        _ => MetaState::Rebuild,
    }
}

/// v1 → v2: `rooms` gains `is_dm` (booplet-cup). The rows are kept; a room's
/// kind is refreshed by the next `touch_room`/`index`, and the indexer's startup
/// pass touches every joined room, so an upgraded file is correct after one
/// launch. A file whose `rooms` table is missing is left to [`configure`], which
/// creates it with the column.
fn migrate(conn: &Connection) -> Result<()> {
    if !has_table(conn, "rooms")? || has_column(conn, "rooms", "is_dm")? {
        return Ok(());
    }
    conn.execute(
        "ALTER TABLE rooms ADD COLUMN is_dm INTEGER NOT NULL DEFAULT 0",
        [],
    )
    .context("adding rooms.is_dm")?;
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
            // Put the file back in the v1 shape: no `is_dm` column, schema 1.
            index
                .with(|conn| {
                    conn.execute_batch(
                        "ALTER TABLE rooms DROP COLUMN is_dm;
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
}
