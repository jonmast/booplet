# booplet-2th — global message search in live builds

Status: **implemented** (2026-11-22; global search live check pending). The design landed as
described under (d), with two adjustments: the substring matcher moved to
`booplet_core::search_text` instead of staying in `ui-model`, and `RoomMeta` owns its strings.
Date: 2026-11-22
Issue: `booplet-2th` (P2, closed pending live check) — "Global message search in live builds"
Related: `booplet-qcv` (P1, **in progress**, another agent) — in-chat full-history
search; `booplet-9yd` — read markers.

## TL;DR

Build a **persistent local index in `booplet-core`**, backed by its own SQLite
file (`<data_dir>/search-index.sqlite3`), with **bodies encrypted at rest** using
the existing Matrix store key. Query newest-first with a bounded scan and a
"search older" continuation. **No FTS5 in v1** — not because it is unavailable
(it is, verified below), but because FTS tokenisation cannot serve the substring
semantics the find bar already has, and it cannot index encrypted bodies.
Expose one API used by both global search (this issue) and in-chat full-history
search (booplet-qcv).

Estimated scope: **3–4 days**, including tests and the backfill worker.

## 1. Today's code and why it is mock-only

| Piece | Where | Note |
|---|---|---|
| Global index | `crates/ui-rune/src/search_state.rs:136` `Search.index: Vec<Indexed>` | "Mock message index for global search (empty on a live backend)" |
| Build | `search_state.rs:385-400` `build_index()` | `#[cfg(feature = "live")] { self.search.index = Vec::new(); }` |
| Query | `search_state.rs:402-438` `run_global()` | chat hits + open chat's loaded timeline + `search_hits::messages(&index, …)` |
| Rows | `search_hits.rs:181-188` `Indexed`, `:195` `index()`, `:222` `messages()` | substring match + snippet ranges; newest-first |
| In-chat | `search_hits.rs:166-176` `in_chat(chat, &timeline, needle)` | only the loaded pages |
| Jump | `search_state.rs:444-482` `accept_global`/`goto_message` | live stops at what is already loaded ("That message is not in the loaded history") |
| Live events | `crates/ui-model/src/live_map.rs:81-159` `EventInput` → `map_event` | pure mapper Matrix/Beeper JSON → `Msg`; reuse it so index text matches bubbles |
| Event cache | `crates/core/src/eventcache.rs:194` `seed_from_history` | already seeds/persists decrypted events per room |
| SDK | matrix-sdk 0.19.1; `EventCache::subscribe_to_room_generic_updates()` (`matrix-sdk-0.19.1/src/event_cache/mod.rs:499`), `RoomEventCache::subscribe()` (`event_cache/caches/room/mod.rs:126`) | both give decrypted `TimelineEvent`s |
| Paths | `crates/core/src/config.rs:98` `state_db()`, `:108` `store_key_marker()` | the index belongs beside them |
| Store key | `crates/core/src/matrix.rs:36-59` | a 32-byte hex key, or a legacy passphrase; already in `SessionRecord` |

Requirements that shape the design: rooms are E2EE, so there is no server
search; results must be newest-first; the index must be local, persistent,
bounded by size/age; results must open the chat at the hit; share machinery with
the in-chat find bar (booplet-qcv).

## 2. Options considered

### (a) Search matrix-sdk's own store

The event cache is in `matrix-sdk-state.sqlite3` (encrypted by matrix-sdk with
the store key). Its schema is private and changes between SDK releases; there is
no query API other than loading whole rooms into memory. Coupling to it would be
fragile and would still need in-Rust filtering. **Rejected.**

### (b) Tantivy (or another full-text engine)

Excellent ranking and tokenisation, but:

- ~40 transitive crates and a sizeable compile-time/disk footprint for a client
  whose whole point is being light (PLAN.md disk constraints).
- Its index is plaintext on disk unless encrypted separately.
- The requirement is newest-first, not BM25 relevance; substring matching (the
  find bar's semantics) still needs an n-gram tokenizer.
- Age/size eviction means segment deletes and merges — more moving parts.

**Rejected for v1.** Reconsider only if search quality (ranking, stemming,
CJK) becomes a product goal.

### (c) A custom in-memory inverted index, persisted on exit

Re-implements tokenisation, prefix/substring matching, crash safety and bounds.
No.

### (d) SQLite table + encrypted rows + newest-first scan (**recommended**)

`rusqlite` 0.40.2 is already in the tree through `matrix-sdk-sqlite` 0.19.1
(`Cargo.lock:5621`; `libsqlite3-sys` 0.38.2 at `:3033`), and `matrix-sdk-sqlite`
links the **system** SQLite (`default-features = false`, no `bundled`, no
`fts5` feature). Adding `rusqlite = "0.40"` to `booplet-core` reuses that exact
compilation and adds no package. The Nix devshell already provides `sqlite`
(`flake.nix:88`).

FTS5 *is* available in the system SQLite used on NixOS: `sqlite`
3.53.3 reports `sqlite_compileoption_used('ENABLE_FTS5') = 1`, and
`CREATE VIRTUAL TABLE … USING fts5` works (checked on this host). So FTS5 is a
real option, but it does not solve the two hard requirements: encrypted bodies
and substring (not word-prefix) matching.

**Decision:** plain `messages` table, bodies encrypted with the store key,
newest-first scan with a cap. Per-row cost is tiny:

- ~100–200 B of ciphertext per message; 150 k messages ≈ 30 MB, well inside the
  disk budget.
- Fetching and decrypting the newest 20 k rows plus a substring scan was estimated
  at single-digit to low-tens of milliseconds; the measured cost at the 150 k-row
  cap is **~85 ms** worst case (83–109 ms across runs; a needle that matches
  nothing) after the v3 index and the allocation fixes, and **under a millisecond** for a term that
  matches (§9). No tokenisation, no per-keystroke index maintenance.
- A "search older" continuation pages by `ts`, matching qcv's incremental
  results requirement.

If measurements later show a problem, the upgrade is a **blind trigram index**
(HMAC of each 3-byte window, stored in a second table) so candidate rows can be
narrowed before decryption. That keeps bodies encrypted. An FTS5 side table is
not the upgrade path for encrypted content.

## 3. Storage design

File: `<Config::data_dir>/search-index.sqlite3` (beside
`matrix-sdk-state.sqlite3`; `data_dir` is already `0700` via
`Config::ensure_dirs`, `config.rs:112-116`).

```sql
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA auto_vacuum = INCREMENTAL;
PRAGMA user_version = 3;

CREATE TABLE meta (k TEXT PRIMARY KEY, v TEXT NOT NULL);
-- key_fingerprint, schema/version, owner (homeserver + user id), last_prune

CREATE TABLE rooms (
  room_id        TEXT PRIMARY KEY,
  name           TEXT NOT NULL,       -- chat name at index time
  network        TEXT,                -- network filter (booplet-cup)
  is_dm          INTEGER NOT NULL DEFAULT 0,  -- DM/group filter (v2)
  newest_ts      INTEGER NOT NULL DEFAULT 0,
  backfill_token TEXT,                -- /messages pagination token
  backfill_done  INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE messages (
  room_id  TEXT NOT NULL,
  event_id TEXT NOT NULL,
  ts       INTEGER NOT NULL,          -- origin_server_ts, ms
  payload  BLOB NOT NULL,             -- nonce(12) || AEAD(sender \0 body)
  PRIMARY KEY (room_id, event_id)
) WITHOUT ROWID;

-- v3: serves `ORDER BY ts DESC, event_id DESC` as an index scan, with no temp
-- B-tree (booplet-8id). It subsumes the old single-column `messages_ts`.
CREATE INDEX messages_ts_event ON messages(ts DESC, event_id DESC);
CREATE INDEX messages_room_ts  ON messages(room_id, ts DESC, event_id DESC);
```

- `PRIMARY KEY (room_id, event_id)` + `INSERT OR REPLACE` makes re-indexing
  idempotent (sync overlaps, edits, a restarted backfill).
- `payload` = ChaCha20-Poly1305 ciphertext of `sender \0 body` with
  `room_id || event_id` as AAD. Key =
  `HKDF-SHA256(ikm = store_key_bytes, salt = b"booplet-search-v1",
  info = b"row")`. `chacha20poly1305` 0.11, `hkdf` 0.13 and `sha2` 0.11 are all
  already in `Cargo.lock` (through matrix-sdk-crypto / secret-service), so this
  adds no packages. `aes-gcm` is not in the lock; do not add it.
- `sender` is encrypted too: a sender display name is personal data and gives
  away who talks to whom even without the body.
- `room_id`/`event_id`/`ts` stay plaintext. They are already visible in the
  Matrix store's metadata and are needed for pruning and paging; encrypting them
  would force full scans.
- On open, compare `meta.key_fingerprint` (HMAC of the key) with the derived
  value. On mismatch (legacy passphrase changed, account re-login, corrupted
  DB), delete the file and rebuild: the data is a cache, not a source of truth.
- `PRAGMA secure_delete = ON` would slow pruning; prefer drop-and-rebuild on
  account change and rely on `incremental_vacuum` for normal pruning.

### Bounds

| Bound | Value | Enforcement |
|---|---|---|
| Age | 365 days | delete `ts < now-365d` at startup and every 5 k inserts |
| Rows | 150 000 | delete oldest beyond the cap in the same transaction |
| Body | 8 KiB per message | truncate at insert; flag with a trailing `…` |
| DB bytes | ~150 MB target | `page_count*page_size` check at prune; hard cap 200 MB |

Prune in a background step (the indexer's own worker), never on the UI thread,
and run `PRAGMA incremental_vacuum(N)` after a prune. Check `df` in the Nix
package/QA per the repo's disk rule.

## 4. Incremental indexing

### Live path (cheap, always on)

In `LiveBackend::run_client` (`crates/ui-model/src/live.rs:692`), after
`client.event_cache().subscribe()`, spawn a task:

```rust
let mut updates = client.event_cache().subscribe_to_room_generic_updates();
while let Some(RoomEventCacheGenericUpdate { room_id }) = updates.recv().await {
    indexer.index_room(&client, &room_id).await;   // off the UI thread
}
```

`index_room` opens `client.event_cache().room(&room_id)` and reads
`cache.events().await` (decrypted `TimelineEvent`s retained by the event cache;
`event_cache/caches/room/mod.rs`), or, if the room's cache is empty, asks
`booplet_core::eventcache::seed_from_history` first. For each event newer than
`rooms.newest_ts` (with a small overlap window, e.g. 1 hour, to catch late
decryption), map it with `live_map::EventInput` → `map_event` and insert:

- only `Kind::Message`/`Kind::Sticker` with non-empty `body`;
- skip `utd`, `redacted`, `notice`, membership, send-status and read-marker;
- for `edited` events, `map_event` already applies `m.new_content`; if the JSON
  relates to another event (`m.relates_to.event_id`), write the body under the
  **target** event id, otherwise a search hit points at the edit event and the
  jump lands on the wrong row. v1: resolve the target when present, else index
  the edit as its own row (never lose text).
- update `rooms.newest_ts`.

This is the only path needed for "messages that arrived while running" and for
rooms the user opens (opening seeds/paginates the cache, which fires a generic
update).

### Startup

1. Open the DB, verify the key, prune.
2. For every joined room, index what the event cache already holds (no network,
   already decrypted). This is fast and covers every chat the app has ever
   opened or seeded.
3. Start the generic-update task.

Do this **after** the first sync/row publish so the inbox paints first; the
indexer must never delay `SessionReady`.

### Backfill (bounded, resumable)

Not all history is in the event cache (245 rooms; only open rooms are seeded).
A background worker pages history per room:

```rust
let mut options = MessagesOptions::backward();
options.limit = 50.into();
options.from = rooms.backfill_token;      // resumable
let page = room.messages(options).await?;
```

`/messages` returns decrypted `TimelineEvent`s (`eventcache.rs:190-193`), so
encrypted rooms work exactly like the seed path. For each page:

- map and insert; stop at the age bound;
- persist `backfill_token = page.end` after each page (crash-safe);
- mark `backfill_done` at the start of history or the age bound;
- throttle: one request at a time, ~250 ms gap, ≤20 k new messages per session,
  rooms in inbox order. Hidden/close-to-tray is the ideal time to run
  (booplet-e16); pause when the user is actively typing in search.

This is deliberately modest: global search over the last year of the chats the
user actually uses, not a full archive. qcv's in-chat search can page further on
demand and feed its hits into the same table, so the two converge over time.

### Deleting and redacting

- A redaction in sync removes the row (`DELETE FROM messages WHERE room_id,
  event_id`). The event cache update carries the redacted event; detect
  `Kind::Redacted` and delete.
- On `leave_room`, delete the room's rows and `rooms` entry.
- On account change (`meta.owner` mismatch), drop the DB.

## 5. API shared with booplet-qcv

Put the store in `crates/core/src/search_index.rs` (feature-gated? It is used by
`live` only; keep it behind `#[cfg(feature = "live")]` in `ui-model` but the
module itself can be compiled always for tests with a temp dir).

```rust
pub struct SearchIndex { conn: Mutex<rusqlite::Connection>, key: [u8; 32] }

pub struct IndexedHit {
    pub room_id: String,
    pub room_name: String,
    pub event_id: String,
    pub sender: String,
    pub snippet: String,
    pub ranges: Vec<Range<usize>>,   // or offsets, so ui-rune builds its own
    pub ts: i64,
}

pub enum SearchScope<'a> {
    Global,
    Room(&'a str),
}

impl SearchIndex {
    pub fn open(config: &Config, store_key: &[u8], owner: &str) -> Result<Self>;
    pub fn index_events(&self, room_id: &str, room_name: &str,
                        events: &[TimelineEvent]) -> Result<usize>;
    pub fn query(&self, scope: SearchScope<'_>, needle: &str,
                 before_ts: Option<i64>, limit: usize,
                 scan_cap: usize) -> Result<Vec<IndexedHit>>;
    pub fn prune(&self, now_ms: i64) -> Result<()>;
}
```

`query` returns newest-first, uses `WHERE ts < ?` for continuation, decrypts in
the newest-first order and stops at `limit` hits or `scan_cap` rows. Snippets
are built with the same rules as `ui-rune::search_hits::snippet` (move that
helper to `booplet-core` or pass offsets; either way the in-chat bar and global
list must highlight identically).

### Integration in `search_state.rs`

- Replace `Search.index: Vec<Indexed>` (`:136`) with `results: Vec<IndexedHit>`
  fed asynchronously; `build_index()` (`:385`) becomes a request:
  `Backend::search_messages(query, generation)` (or a direct handle to the
  index) answering `BackendEvent::SearchResults { generation, rows }`.
- `run_global()` (`:402`) keeps chat-name hits and the open timeline's loaded
  hits first (instant, authoritative), then appends index rows outside the open
  room; dedupe by `(chat_id, msg_id)`.
- `accept_global()` → `goto_message()` (`:463`) needs the live jump that qcv is
  building: select the room, load around the event (`/context` or repeated
  `/messages` around `ts`), then `scroll_center` + flash. Until that lands, a
  live hit can still select the chat and toast "not in the loaded history" —
  i.e. the current behaviour, but now the hit is at least discoverable.
- In-chat: `SearchMsg::Changed` → `run_find()` (`:318`) should show loaded-page
  hits immediately, then ask the index for `SearchScope::Room(selected)` with
  the same continuation pattern; the current count/next/prev logic works on a
  growing `hits` list as long as `current` stays an id (it does, `:131-135`).

### Coordination with booplet-qcv

qcv is **in progress by another agent** and touches the same files. Do not
implement this index concurrently; land it as the substrate qcv consumes:

1. Write `crates/core/src/search_index.rs` + tests (no UI changes).
2. Wire the live indexer (generic-update task + backfill worker) and the
   `BackendEvent::SearchResults` plumbing.
3. Then qcv (or a follow-up) changes `search_state.rs`/`search_hits.rs` to use
   it for both surfaces and adds the live jump.

If qcv ships first with an event-cache-only, in-memory implementation, keep its
UI and replace its data source with `SearchIndex::query`; the hit shape above
is chosen to make that a small change.

## 6. Filters (ux-spec #15) — implemented by booplet-cup

The global layer has a filter row under the scope chips: one network chip per network the inbox
holds, DM/group chips and a time window (any / past day / week / month / year). Chat results and
message results are both narrowed.

- **Network** is `rooms.network`, the label the inbox row shows (`Chat.network.label()`).
- **DM vs group** needed a stored flag, because a bridge group can have two members. Schema v2
  adds `rooms.is_dm INTEGER NOT NULL DEFAULT 0`; `RoomMeta` carries the inbox row's `is_dm` and
  every write path (`touch_room`, `index`, `set_backfill`) refreshes it. A v1 file is **migrated
  in place** (`ALTER TABLE rooms ADD COLUMN`, rows kept) rather than rebuilt: the key/owner
  fingerprint check still decides rebuild-vs-read, and a migrated row's kind is corrected by the
  indexer's startup `touch_room` pass. Only a key or owner mismatch (or a schema this build does
  not know) rebuilds.
- **Time** is `messages.ts >= since` (inclusive) on the same `messages_ts` index the newest-first
  order uses; it is computed once when the layer opens or a time chip is picked
  (`Search::time_anchor`), so a query and its continuation share one absolute bound.
- **Continuation** repeats the request's `Filters` snapshot (stored in `Remote`), and a chip
  change is a new generation with no cursor, so "search older" can never widen a filtered list.
- **Mock** has no SQL: the same predicate narrows its in-memory index by chat row and by each
  row's own `ts`, so a mock test and a live query agree.
- Filters are session state (like the scope), not persisted in `ui-settings.json`. Persisting
  them is a cheap follow-up if it turns out to matter.

Cost: one residual `WHERE` per filter over at most `DEFAULT_SCAN_CAP` rows; no extra
decryption. A filtered scan is never more expensive than the unfiltered one it replaces.

## 7. Tests

- Unit (tempdir): insert → query newest-first; substring and case-insensitivity
  match `search_hits`; continuation (`before_ts`) returns the next page; cap
  stops the scan; redaction deletes; leave deletes; prune by age/rows/size;
  wrong key fingerprint rebuilds; ciphertext does not contain the body.
- Mapper parity: index the same fixture `EventInput` set used by `live_map`
  tests and assert the hit bodies/senders equal what the timeline maps.
- Backfill: a fake pager (trait) or matrix-sdk's mock server (`MatrixMockServer`
  is already a dev-dependency of `core`, `Cargo.toml:48`) driving two pages,
  a restart, and a resumed token.
- Live QA (user): open a chat not visited this session, Ctrl+Shift+F for a
  distinctive word from months ago, click → chat opens at the message.

## 8. Recommendation

Adopt **(d)**: one SQLite file in `booplet-core`, rows encrypted with the
existing store key, newest-first bounded scans, incremental indexing from the
event cache and a throttled `/messages` backfill, one API shared with qcv.
It adds **no new dependency** (rusqlite is already compiled by matrix-sdk,
ChaCha20-Poly1305/HKDF/SHA-2 are already in the lock), keeps decrypted text off
disk, matches the find bar's substring semantics, and is simple enough to finish
in 3–4 days. Keep FTS5/tantivy on the shelf; the only likely future upgrade is a
blind trigram table if scan cost ever becomes visible.

## 9. Scan cost and backfill tuning (booplet-8id, 2026-11-23)

Measured on the reference machine (16 cores, load average ~1.8, release build) with a
synthetic index at the row cap: **150 000 rows**, ~200-byte bodies, **54.2 MB** on disk
(~30 MB of ciphertext plus pages/indexes). The benchmark is an `#[ignore]` test so it never
runs in the gates; it asserts structure (row cap, scan cap, window) and prints the numbers:

```sh
cargo test -p booplet-core --release search_index::tests::the_scan_budget_at_the_row_cap \
    -- --ignored --nocapture
```

| Query | Rows decrypted | Time (best of 3) |
|---|---|---|
| full-cap miss (needle matches nothing) | 20 000 (the cap) | **~85 ms** (83–109 ms across runs; ~4.2–5.4 µs/row) |
| common term ("lorem") | 10 (stops at `limit`) | **0.08–0.4 ms** |
| DM-filtered miss | 20 000 | 93–113 ms |
| 10-day window (miss) | 14 400 | 125–150 ms before the range fix, **62–79 ms** after |
| breakdown of the full-cap page | — | fetch ~26–36 ms, decrypt ~55–69 ms, matcher ~45 ms (not in the query path any more) |

What the measurement changed:

1. **The order was sorted, not indexed.** With only `messages_ts(ts DESC)`, SQLite's plan
   for `ORDER BY ts DESC, event_id DESC` was `SCAN m USING INDEX messages_ts` +
   `USE TEMP B-TREE FOR LAST TERM OF ORDER BY`: it copied every candidate row (payloads
   included) into a temp B-tree before the `LIMIT` could stop. A full-cap miss took
   **231 ms**. Schema v3 replaces the index with `messages_ts_event (ts DESC, event_id
   DESC)`; the plan is now a single ordered index scan, and a test asserts both the index
   and the absence of `TEMP B-TREE` (`the_newest_first_page_is_served_by_the_ordered_index`).
2. **`(?n IS NULL OR ts >= ?n)` is not a range.** The parameterised plan fell back to
   `SCAN` (residual filter), so a 10-day window walked the whole 150 000-row index to
   return 14 400 rows: 150 ms. `page_sql` now builds only the clauses that are present,
   so a present bound is a plain comparison (`SEARCH ... (ts>?)`) and the window is
   proportional to its rows (79 ms).
3. **Per-row allocations dominated the rest.** The scan decrypted into a fresh `Vec` and
   built two `String`s per row, then built a full snippet (flattened `String`, char and
   offset vectors) for every non-matching row. Now one plaintext buffer is reused for the
   page, text/blob columns are read through `ValueRef` without allocating, and
   `search_text::contains` (KMP, no haystack allocation) is asked before a snippet is
   built. This took the full-cap miss from ~127 ms (after 1) to **~85 ms**.

Conclusion: the `DEFAULT_SCAN_CAP = 20 000` bound is enough; the remaining cost is the
ChaCha20-Poly1305 decrypt (~1.2 µs/200 B on this CPU) plus SQLite row materialisation, and
it is only paid by a needle that matches nothing (or matches only very old rows). No
trigram table is needed at this size. If the cap or the age bound grows, re-run the bench
before changing anything else.

**Backfill pause.** The indexer's `/messages` backfill now checks a flag between pages: while
the global search layer is open, the tick is skipped (the queue and the room's stored token
are untouched, so the resume is the same page). The UI sets the flag on `SearchMsg::Open` and
clears it on `Close`/`FindInChat` through `Backend::set_search_active`; the live backend
stores it in `SessionShared`, and `BackfillGate` is the tested policy. This keeps a
background decrypting page from competing with the reader's query on the same SDK client.
