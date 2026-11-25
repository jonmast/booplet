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
use rusqlite::{Connection, OptionalExtension, params};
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

mod crypto;
mod schema;

use self::crypto::{key_fingerprint, row_aad, row_key, truncate_body};
use self::schema::{
    MetaState, configure, file_bytes, flag, meta_state, migrate, page_sql, remove_files,
    room_progress_row,
};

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

#[cfg(test)]
mod tests;
