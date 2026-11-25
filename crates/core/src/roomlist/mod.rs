//! Classic `/sync` room list for the Beeper inbox.
//!
//! Beeper's native Simplified Sliding Sync only exposes a handful of Synapse
//! shell rooms; every `:beeper.local` bridged chat is invisible to it (see
//! PLAN.md "MEASURED" and docs/STATUS.md "Sync and protocol findings"). This
//! module therefore drives the inbox from classic `/sync`, which returns the
//! whole account.
//!
//! Two layers live here:
//!
//! * **Pure data** (`RoomRow`, `RoomListModel`, `RoomDiff`): the category
//!   mapping, recency/pin ordering and incremental diffs. Fixture-tested with no
//!   Matrix client.
//! * **The driver** (`ClassicRoomList`): warm-start seeding from a small local
//!   row cache, a store-backed reconcile pass, one-shot sync handling, and the
//!   long-running sync loop with restart/backoff. A persisted sync token lives
//!   in the matrix-sdk store, so a warm start is incremental.
//!
//! The parts live beside this file (booplet-8zm): `preview.rs` (preview
//! extraction and the warm-preview fill), `cache.rs` (the local row cache),
//! `classic.rs` (the sync driver), `avatars.rs` (avatar/name resolution) and
//! `tests.rs`.
//!
//! READ-ONLY: this module only calls `/sync`, `GET /rooms/{id}/messages` and
//! local store reads. It never sends messages, receipts, typing, reactions,
//! edits, redactions or account-data writes. Presence is explicitly `offline`
//! so a test build does not mark the real account online.

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::bridges::BridgeInventory;
use crate::classify::ChatType;
use crate::features::RoomCapabilities;
use crate::util::is_displayable_name;

mod avatars;
mod cache;
mod classic;
mod preview;
mod sync;

pub use cache::{cache_path, load_cache, save_cache};
pub use classic::ClassicRoomList;
pub use preview::{
    MessagePreview, message_preview_from_json, newest_message_ts, per_message_displayname,
    pick_sender_name, preview_from_event, preview_from_events, preview_line,
};

/// Run a preview history fetch for at most this many rows (the first screen).
pub const FIRST_SCREEN_ROWS: usize = 24;
/// Concurrent read-only history fetches while filling previews.
pub const PREVIEW_CONCURRENCY: usize = 3;
const PREVIEW_CHARS: usize = 40;
/// v4 stores a resolved preview sender *display name* (`preview_sender`) plus
/// the raw id and per-message profile it came from. v3 stored the raw id in
/// `preview_sender`, which UIs prettified into UUID-looking labels.
const CACHE_VERSION: u32 = 4;
/// Neutral label when no sender name can be resolved (never a raw id).
const SENDER_FALLBACK: &str = "Someone";
/// How long the server may hold a long-poll `/sync` request.
const SYNC_TIMEOUT: Duration = Duration::from_secs(30);
/// An arrival whose message is older than this before the stream went live is
/// catch-up the server split across several responses (a long backlog, a
/// reconnect), not a message for the person at the machine. The slack absorbs
/// ordinary clock skew between this host and the server.
const ARRIVAL_SLACK_MS: i64 = 60_000;

// ---------------------------------------------------------------------------
// Pure data
// ---------------------------------------------------------------------------

/// One inbox row. Plain data: the Rune UI maps it to its own view model, the
/// CLI renders it directly, and the local row cache serialises it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoomRow {
    pub room_id: String,
    pub name: String,
    #[serde(default)]
    pub network: Option<String>,
    #[serde(default)]
    pub network_display: Option<String>,
    /// The chat avatar's `mxc://` URI. For an encrypted avatar this is the
    /// `url` inside [`RoomRow::avatar_file`].
    #[serde(default)]
    pub avatar_url: Option<String>,
    /// Encrypted chat avatar (`avatar_file`, an `EncryptedFileInfo`). Kept as
    /// verbatim JSON so the row cache and the UI's media layer can decrypt it
    /// without this crate owning Matrix media types.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_file: Option<serde_json::Value>,
    pub chat_type: ChatType,
    #[serde(default)]
    pub is_space: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub members: u32,
    /// Joined members (non-self, displayed names) for composite avatars.
    #[serde(default)]
    pub member_names: Vec<String>,
    /// Sort key: timestamp (ms) of the newest *real message* in the room, in
    /// or out, including bridged ones. State, membership, bridge-status notices,
    /// receipts, reactions and edits do not move it.
    #[serde(default)]
    pub ts_ms: i64,
    /// Latest message body (already shortened for the inbox).
    #[serde(default)]
    pub preview: Option<String>,
    /// Display name of the preview sender, already resolved for the UI. This is
    /// never a raw Matrix id or UUID; `None` for own messages and 1:1 DMs.
    #[serde(default)]
    pub preview_sender: Option<String>,
    /// Raw Matrix id of the preview sender (diagnostics, avatar lookup).
    #[serde(default)]
    pub preview_sender_id: Option<String>,
    /// Beeper per-message profile displayname (`com.beeper.per_message_profile`)
    /// carried by the preview event, kept for later resolution.
    #[serde(default)]
    pub preview_sender_profile: Option<String>,
    #[serde(default)]
    pub preview_own: bool,
    /// The latest message could not be decrypted (no keys yet).
    #[serde(default)]
    pub preview_utd: bool,
    /// Megolm session id of the UTD preview, used to pull the key from the
    /// backup or to retry after a key arrives from another own device.
    #[serde(default)]
    pub preview_session_id: Option<String>,
    /// The backup was asked for `preview_session_id` and did not have it; do not
    /// refetch history for this row on every start. Cleared when a room key for
    /// the room arrives from another device.
    #[serde(default)]
    pub preview_key_missing: bool,
    #[serde(default)]
    pub preview_deleted: bool,
    /// The latest message arrived decrypted rather than as plaintext.
    #[serde(default)]
    pub preview_decrypted: bool,
    #[serde(default)]
    pub preview_ts_ms: Option<i64>,
    /// A preview lookup was attempted for this row (prevents repeated history
    /// fetches for rooms that genuinely have no message).
    #[serde(default)]
    pub preview_checked: bool,
    #[serde(default)]
    pub unread_messages: u32,
    #[serde(default)]
    pub highlights: u32,
    #[serde(default)]
    pub marked_unread: bool,
    #[serde(default)]
    pub pinned: bool,
    /// `m.favourite` tag `order` (0..1). `None` means pinned without an order,
    /// which the spec (and Beeper's clients) sort after every ordered pin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_order: Option<f64>,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub low_priority: bool,
    /// `com.beeper.room_features`: every action the UI offers for this room.
    /// An older cache (and a native room without the event) defaults to the
    /// native-room [`RoomCapabilities`], which allows everything.
    #[serde(default)]
    pub caps: RoomCapabilities,
}

impl RoomRow {
    /// Beeper's unified inbox: not hidden, not archived, not low priority.
    pub fn in_inbox(&self) -> bool {
        !self.hidden && !self.archived && !self.low_priority && !self.is_space
    }

    pub fn has_preview(&self) -> bool {
        self.preview.is_some() || self.preview_utd
    }

    /// Sorting key: pinned chats first, then the newest real message.
    ///
    /// This is Beeper's inbox order: a chat only moves when someone sends a
    /// message (`m.room.message` / `m.sticker`, or an encrypted event that
    /// decrypts to one). State events, membership changes, bridge status
    /// notices, receipts, reactions and edits leave the position alone.
    pub fn sort_key(&self) -> (bool, i64) {
        (self.pinned, self.ts_ms)
    }

    /// Merge a freshly built row with the cached one so a partial store read
    /// never erases a known preview/name/network.
    fn merge(mut self, old: &RoomRow) -> RoomRow {
        self.ts_ms = self.ts_ms.max(old.ts_ms);
        if self.name.trim().is_empty() || (self.name == self.room_id && old.name != old.room_id) {
            self.name = old.name.clone();
        }
        if self.avatar_url.is_none() {
            self.avatar_url = old.avatar_url.clone();
            self.avatar_file = old.avatar_file.clone();
        }
        if self.network.is_none() {
            self.network = old.network.clone();
            self.network_display = old.network_display.clone();
        }
        if self.members == 0 {
            self.members = old.members;
        }
        if self.member_names.is_empty() {
            self.member_names = old.member_names.clone();
        }
        // No preview information in this update: keep the cached one.
        if self.preview.is_none() && !self.preview_utd {
            self.preview = old.preview.clone();
            self.preview_sender = old.preview_sender.clone();
            self.preview_sender_id = old.preview_sender_id.clone();
            self.preview_sender_profile = old.preview_sender_profile.clone();
            self.preview_own = old.preview_own;
            self.preview_utd = old.preview_utd;
            self.preview_session_id = old.preview_session_id.clone();
            self.preview_key_missing = old.preview_key_missing;
            self.preview_deleted = old.preview_deleted;
            self.preview_decrypted = old.preview_decrypted;
            self.preview_ts_ms = old.preview_ts_ms;
            self.preview_checked = old.preview_checked;
        }
        if self.unread_messages == 0 {
            self.unread_messages = old.unread_messages;
        }
        self
    }

    /// Display-ready sender label for the preview, or `None` when a sender name
    /// is not shown (own message or 1:1 DM). Never returns a raw id or UUID.
    pub fn sender_label(&self) -> Option<String> {
        if self.preview_own || self.chat_type == ChatType::Dm {
            return None;
        }
        Some(
            self.preview_sender
                .as_deref()
                .map(str::trim)
                .filter(|name| is_displayable_name(name))
                .unwrap_or(SENDER_FALLBACK)
                .to_owned(),
        )
    }

    /// Beeper's one-line inbox preview.
    ///
    /// Own messages are prefixed with `You:`, group chats with the resolved
    /// sender (`Sender: …`), and 1:1 DMs are just the body. The sender is
    /// sanitised here too, so a stale raw id can never reach the UI.
    pub fn preview_line(&self) -> String {
        if self.preview_utd {
            return "Waiting for message keys".to_owned();
        }
        let Some(body) = self.preview.as_deref() else {
            return String::new();
        };
        preview_line(
            body,
            self.preview_sender.as_deref(),
            self.preview_own,
            self.chat_type,
        )
    }
}

// ---------------------------------------------------------------------------
// Arrivals (booplet-184)
// ---------------------------------------------------------------------------

/// One genuinely new message, as the inbox sync saw it.
///
/// This is the notification trigger for live builds: a live backend publishes
/// inbox *diffs*, not timeline appends, so "a message arrived" has to come from
/// the row that moved. Plain values only: core never builds a `Msg`, and the UI
/// never needs the room's timeline to decide.
///
/// A row's `ts_ms` is the newest *real message* (see [`RoomRow::ts_ms`]), so a
/// state, receipt, reaction, edit or redaction can never produce one. In
/// addition the driver drops the first response of every sync-stream generation
/// (startup, warm start, reconnect), so catch-up and backfill are silent; see
/// [`ClassicRoomList::run`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arrival {
    pub room_id: String,
    /// The chat's display name: a DM's sender, a group's name.
    pub name: String,
    /// The bridge (Beeper account) the room belongs to, for per-account
    /// notification overrides.
    pub network: Option<String>,
    pub chat_type: ChatType,
    /// Display name of the sender. `None` for a DM (the chat is the sender) and
    /// when the preview carried no resolvable name.
    pub sender: Option<String>,
    /// The decrypted one-line preview, when there is one.
    pub body: Option<String>,
    /// The newest message could not be decrypted: notify with a placeholder,
    /// never the ciphertext.
    pub utd: bool,
    /// The server counted this message as naming us (mentions and replies).
    pub mention: bool,
    pub muted: bool,
    pub low_priority: bool,
    pub ts_ms: i64,
}

/// Did `row` bring a genuinely new message, relative to the row it replaces?
///
/// Pure on purpose: the policy's tests build rows and assert on values, and the
/// driver only has to call this before `upsert` (which merges the rows).
///
/// Not an arrival:
/// * a row with no message at all (`ts_ms == 0`);
/// * a row whose newest message did not move (`old.ts_ms == row.ts_ms`): a
///   receipt, edit, reaction, redaction or unread-state change;
/// * our own message from another device (`preview_own`), and a newest message
///   that was redacted (`preview_deleted`);
/// * a space (its "messages" are not a conversation) and a hidden room (Beeper
///   keeps it out of the inbox, so there is nothing to open).
pub fn arrival_from(old: Option<&RoomRow>, row: &RoomRow) -> Option<Arrival> {
    if row.is_space || row.hidden || row.preview_deleted || row.preview_own || row.ts_ms <= 0 {
        return None;
    }
    let advanced = old.is_none_or(|old| row.ts_ms > old.ts_ms);
    if !advanced {
        return None;
    }
    let highlights_before = old.map_or(0, |old| old.highlights);
    Some(Arrival {
        room_id: row.room_id.clone(),
        name: row.name.clone(),
        network: row.network.clone(),
        chat_type: row.chat_type,
        sender: row.preview_sender.clone(),
        body: row.preview.clone(),
        utd: row.preview_utd,
        mention: row.highlights > highlights_before,
        muted: row.muted,
        low_priority: row.low_priority,
        ts_ms: row.ts_ms,
    })
}

/// Which arrivals from one sync response are live news for the person at the
/// machine?
///
/// * `catch_up` — this is the first response of a sync-stream generation, so
///   everything in it was sent while the process was not listening: cold start,
///   warm start after the app was closed, a reconnect after a network drop, or a
///   server error. Nothing in it is new, and nothing may notify.
/// * otherwise, an arrival whose message is older than the moment the stream
///   went live (`live_since_ms`, minus [`ARRIVAL_SLACK_MS`] for clock skew) is
///   backlog the server split across several responses.
///
/// Pure, so the acceptance rule "initial sync, catch-up and backfill are quiet"
/// is a unit test rather than a live experiment.
pub fn live_arrivals(arrivals: Vec<Arrival>, catch_up: bool, live_since_ms: i64) -> Vec<Arrival> {
    if catch_up {
        return Vec::new();
    }
    let floor = live_since_ms.saturating_sub(ARRIVAL_SLACK_MS);
    arrivals
        .into_iter()
        .filter(|arrival| arrival.ts_ms >= floor)
        .collect()
}

/// Incremental room-list change. The UI applies these; it never rebuilds the
/// full list per sync.
#[derive(Debug, Clone, PartialEq)]
pub enum RoomDiff {
    /// One-time seed (warm-start cache). `Added` is used for a cold start.
    Reset(Vec<RoomRow>),
    Added(RoomRow),
    Updated(RoomRow),
    Removed {
        room_id: String,
    },
}

/// Diff engine + ordering. No Matrix types.
#[derive(Debug, Default)]
pub struct RoomListModel {
    rows: HashMap<String, RoomRow>,
    seeded: bool,
}

impl RoomListModel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Seed from the warm-start cache. Returns a single `Reset` so the UI can
    /// paint all rows in one splice.
    pub fn seed(&mut self, rows: Vec<RoomRow>) -> Vec<RoomDiff> {
        self.rows = rows
            .into_iter()
            .map(|row| (row.room_id.clone(), row))
            .collect();
        self.seeded = true;
        if self.rows.is_empty() {
            Vec::new()
        } else {
            vec![RoomDiff::Reset(self.snapshot())]
        }
    }

    pub fn is_seeded(&self) -> bool {
        self.seeded
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn get(&self, room_id: &str) -> Option<&RoomRow> {
        self.rows.get(room_id)
    }

    /// Apply rebuilt rows. Only changed rows produce diffs.
    pub fn upsert(&mut self, rows: impl IntoIterator<Item = RoomRow>) -> Vec<RoomDiff> {
        let mut out = Vec::new();
        for row in rows {
            match self.rows.get(&row.room_id) {
                None => {
                    out.push(RoomDiff::Added(row.clone()));
                    self.rows.insert(row.room_id.clone(), row);
                }
                Some(old) if *old == row => {}
                Some(old) => {
                    let merged = row.merge(old);
                    if merged != *old {
                        out.push(RoomDiff::Updated(merged.clone()));
                        self.rows.insert(merged.room_id.clone(), merged);
                    }
                }
            }
        }
        out
    }

    pub fn remove(&mut self, room_id: &str) -> Option<RoomDiff> {
        self.rows.remove(room_id)?;
        Some(RoomDiff::Removed {
            room_id: room_id.to_owned(),
        })
    }

    /// All rows, pinned first then by recency (Beeper inbox ordering).
    pub fn snapshot(&self) -> Vec<RoomRow> {
        let mut rows: Vec<RoomRow> = self.rows.values().cloned().collect();
        rows.sort_by_key(|row| {
            (
                std::cmp::Reverse(row.sort_key().0),
                std::cmp::Reverse(row.sort_key().1),
            )
        });
        rows
    }
}
// ---------------------------------------------------------------------------
// Sync driver
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub struct ClassicOptions {
    /// Events per room timeline in `/sync` (messages may be followed by bridge
    /// metadata, so 1 is not enough).
    pub timeline_limit: u32,
    /// Long-poll timeout for one `/sync` request.
    pub sync_timeout: Duration,
    /// Force a full initial sync (`SyncToken::NoToken`) instead of the stored
    /// token. Local-only; used by cold-start measurements.
    pub force_initial_sync: bool,
    /// How many rows get an on-demand history preview.
    pub preview_rows: usize,
    pub preview_concurrency: usize,
}

impl Default for ClassicOptions {
    fn default() -> Self {
        Self {
            timeline_limit: 20,
            sync_timeout: SYNC_TIMEOUT,
            force_initial_sync: false,
            preview_rows: FIRST_SCREEN_ROWS,
            preview_concurrency: PREVIEW_CONCURRENCY,
        }
    }
}

/// Events emitted by the sync driver.
#[derive(Debug)]
pub enum RoomListEvent {
    Diffs(Vec<RoomDiff>),
    /// Genuinely new messages from a live sync response (booplet-184). Emitted
    /// *after* the `Diffs` of the same batch, so the row a notification names is
    /// already in the UI. Never emitted for the first response of a sync-stream
    /// generation, and never for the cache/store/preview passes.
    Arrived(Vec<Arrival>),
    /// `com.beeper.bridge_state` changed during sync.
    Accounts(BridgeInventory),
    /// Non-fatal problem (sync retry, malformed data).
    Warning(String),
}

/// Result of handling one sync response.
#[derive(Debug, Default)]
pub struct SyncOutcome {
    pub diffs: Vec<RoomDiff>,
    /// Genuinely new messages in this response, in room order. The sync loop
    /// clears this for a generation's first response (catch-up) before emitting
    /// it; a one-shot caller (`sync_once`) gets it as-is and must not notify.
    pub arrivals: Vec<Arrival>,
    pub inventory: Option<BridgeInventory>,
    /// Account data (bridge list / m.direct) changed: rebuild every row.
    pub needs_reconcile: bool,
}

/// Convenience: rows grouped by network for the headless report.
pub fn network_counts(rows: &[RoomRow]) -> Vec<(String, usize)> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for row in rows.iter().filter(|row| row.in_inbox()) {
        *counts
            .entry(
                row.network
                    .clone()
                    .unwrap_or_else(|| "(unknown)".to_owned()),
            )
            .or_default() += 1;
    }
    let mut out: Vec<(String, usize)> = counts.into_iter().collect();
    // Deterministic: most rooms first, then network id.
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out
}

#[cfg(test)]
mod tests;
