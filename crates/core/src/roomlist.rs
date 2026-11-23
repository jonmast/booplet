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
//! READ-ONLY: this module only calls `/sync`, `GET /rooms/{id}/messages` and
//! local store reads. It never sends messages, receipts, typing, reactions,
//! edits, redactions or account-data writes. Presence is explicitly `offline`
//! so a test build does not mark the real account online.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use futures_util::StreamExt;
use matrix_sdk::config::SyncSettings;
use matrix_sdk::deserialized_responses::{TimelineEvent, TimelineEventKind};
use matrix_sdk::ruma::api::client::filter::FilterDefinition;
use matrix_sdk::ruma::api::client::filter::LazyLoadOptions;
use matrix_sdk::ruma::api::client::sync::sync_events::v3::Filter;
use matrix_sdk::ruma::presence::PresenceState;
use matrix_sdk::ruma::{OwnedRoomId, RoomId, UserId};
use matrix_sdk::sync::SyncResponse;
use matrix_sdk::{Client, Room, RoomState};
use matrix_sdk_base::latest_event::LatestEventValue;
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use crate::bridges::{BRIDGE_STATE_EVENT, BridgeInventory, BridgeStateSource, parse_bridge_state};
use crate::classify::{ChatType, RoomFacts, classify};
use crate::config::Config;
use crate::features::RoomCapabilities;
use crate::report::room_facts;
use crate::util::{
    fallback_sender_name, is_displayable_name, looks_like_service_user, now_ms, preview_body,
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

/// Pick a display name from the resolution sources, in Beeper's order.
///
/// 1. the room member's `m.room.member` displayname (state store, then
///    on-demand fetch by the async resolver);
/// 2. Beeper's per-message profile on the event;
/// 3. the user's global profile;
/// 4. a neutral fallback (`Someone` for ghosts/UUIDs, otherwise a readable
///    localpart).
///
/// Each candidate is validated: a UUID or opaque remote id stored as a display
/// name is skipped rather than shown.
pub fn pick_sender_name(
    sender_id: &str,
    member: Option<&str>,
    per_message: Option<&str>,
    global: Option<&str>,
) -> String {
    for candidate in [member, per_message, global] {
        if let Some(name) = candidate.map(str::trim).filter(|n| is_displayable_name(n)) {
            return name.to_owned();
        }
    }
    fallback_sender_name(sender_id)
}

/// Pure preview-line formatting shared by every UI.
///
/// * own message → `You: body` (in DMs too);
/// * 1:1 DM → `body` (Beeper does not prefix the sender in a DM);
/// * group → `Sender: body`, with a neutral `Someone` when the name is missing.
pub fn preview_line(body: &str, sender: Option<&str>, own: bool, chat_type: ChatType) -> String {
    if own {
        return format!("You: {body}");
    }
    if chat_type == ChatType::Dm {
        return body.to_owned();
    }
    let name = sender
        .map(str::trim)
        .filter(|name| is_displayable_name(name))
        .unwrap_or(SENDER_FALLBACK);
    format!("{name}: {body}")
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
// Preview extraction
// ---------------------------------------------------------------------------

/// Latest message-like event in a sync/history window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MessagePreview {
    /// Empty for an undecryptable event.
    pub body: String,
    #[serde(default)]
    pub sender: Option<String>,
    /// Beeper per-message profile displayname for this event, when present.
    #[serde(default)]
    pub sender_name: Option<String>,
    #[serde(default)]
    pub own: bool,
    #[serde(default)]
    pub utd: bool,
    /// Megolm session id when the event was undecryptable.
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub deleted: bool,
    /// Decrypted (Megolm) rather than plaintext.
    #[serde(default)]
    pub decrypted: bool,
    #[serde(default)]
    pub ts_ms: Option<i64>,
    /// Timestamp that may move the inbox row. `None` for edits: they update
    /// the preview text but must not bump the chat.
    #[serde(default)]
    pub sort_ts_ms: Option<i64>,
}

/// Newest message-like event in `events` (oldest → newest). Reactions, edits'
/// relation events, membership and bridge metadata events are skipped.
pub fn preview_from_events(events: &[TimelineEvent], me: &str) -> Option<MessagePreview> {
    // A redaction is newer than the message it deletes, but it only changes the
    // inbox preview when it targets the newest message. Scan past redactions
    // and mark the preview deleted only if the target matches.
    let mut redacted: Option<String> = None;
    for event in events.iter().rev() {
        if let Ok(raw) = serde_json::to_value(event.kind.raw())
            && is_redaction(&raw)
        {
            if redacted.is_none() {
                redacted = raw
                    .get("content")
                    .and_then(|content| content.get("redacts"))
                    .and_then(|target| target.as_str())
                    .map(str::to_owned);
            }
            continue;
        }
        let Some(mut preview) = preview_from_event(event, me) else {
            continue;
        };
        if let Some(target) = redacted.as_deref()
            && event.event_id().is_some_and(|id| id.as_str() == target)
        {
            preview.body = "Message deleted".to_owned();
            preview.deleted = true;
        }
        return Some(preview);
    }
    None
}

/// Latest message preview for one event, or `None` when the event should not
/// appear as an inbox preview (state, reaction, typing, bridge metadata…).
pub fn preview_from_event(event: &TimelineEvent, me: &str) -> Option<MessagePreview> {
    let raw = serde_json::to_value(event.kind.raw()).ok()?;
    let sender = raw
        .get("sender")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);
    let sender_name = per_message_displayname(&raw);
    let own = sender.as_deref() == Some(me);
    let ts_ms = event.timestamp.map(|t| u64::from(t.0) as i64);

    if let TimelineEventKind::UnableToDecrypt { utd_info, .. } = &event.kind {
        return Some(MessagePreview {
            body: String::new(),
            sender,
            sender_name,
            own,
            utd: true,
            session_id: utd_info.session_id.clone(),
            deleted: false,
            decrypted: false,
            ts_ms,
            sort_ts_ms: ts_ms,
        });
    }

    let body = message_preview_from_json(&raw)?;
    let deleted = is_redacted(&raw) || is_redaction(&raw);
    // An edit is newer than the message it replaces, but the chat must not
    // jump: only the original message has a sort timestamp.
    let sort_ts_ms = if is_edit(&raw) { None } else { ts_ms };
    Some(MessagePreview {
        body: preview_body(&body, PREVIEW_CHARS),
        sender,
        sender_name,
        own,
        utd: false,
        session_id: None,
        deleted,
        decrypted: matches!(event.kind, TimelineEventKind::Decrypted(_)),
        ts_ms,
        sort_ts_ms,
    })
}

/// `com.beeper.per_message_profile.displayname` of a message event (or of its
/// edit replacement, which is authoritative for previews).
pub fn per_message_displayname(raw: &serde_json::Value) -> Option<String> {
    let content = raw.get("content")?;
    let profile = |value: &serde_json::Value| {
        value
            .get("com.beeper.per_message_profile")
            .and_then(|profile| profile.get("displayname"))
            .and_then(|name| name.as_str())
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(ToOwned::to_owned)
    };
    profile(content.get("m.new_content").unwrap_or(content)).or_else(|| profile(content))
}

/// Pure JSON → inbox preview body. Returns `None` for events that are not
/// message-like (so the caller can keep looking further back).
pub fn message_preview_from_json(raw: &serde_json::Value) -> Option<String> {
    let event_type = raw.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if is_redaction(raw) || is_redacted(raw) {
        return Some("Message deleted".to_owned());
    }
    if !matches!(event_type, "m.room.message" | "m.sticker") {
        return None;
    }
    let mut content = raw.get("content").cloned().unwrap_or_default();
    // An edit's replacement content is authoritative for previews.
    if let Some(new) = content.get("m.new_content").cloned() {
        content = new;
    }
    let profile = content
        .get("com.beeper.per_message_profile")
        .and_then(|p| p.get("displayname"))
        .and_then(|v| v.as_str());
    let msgtype = content
        .get("msgtype")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let body = content.get("body").and_then(|v| v.as_str()).unwrap_or("");

    let mut text = match (event_type, msgtype) {
        (_, "m.text") => body.to_owned(),
        (_, "m.emote") => format!("* {body}"),
        (_, "m.notice") => body.to_owned(),
        (_, "m.image") => media_body("[photo]", body),
        (_, "m.file") => media_body("[file]", body),
        (_, "m.audio") => {
            if content.get("org.matrix.msc3245.voice").is_some() {
                "[voice message]".to_owned()
            } else {
                media_body("[audio]", body)
            }
        }
        (_, "m.video") => media_body("[video]", body),
        (_, "m.location") => "[location]".to_owned(),
        ("m.sticker", _) => "[sticker]".to_owned(),
        ("m.room.message", "") => {
            if body.is_empty() {
                "[message]".to_owned()
            } else {
                body.to_owned()
            }
        }
        ("m.room.message", other) => format!("[{other}]"),
        _ => return None,
    };
    text = text.replace('\n', " ");
    if let Some(profile) = profile
        && let Some(rest) = text.strip_prefix(&format!("{profile}: "))
    {
        text = rest.to_owned();
    }
    Some(text)
}

fn media_body(kind: &str, body: &str) -> String {
    if body.is_empty() {
        kind.to_owned()
    } else {
        format!("{kind} {body}")
    }
}

fn is_redaction(raw: &serde_json::Value) -> bool {
    raw.get("type").and_then(|v| v.as_str()) == Some("m.room.redaction")
}

/// An edit (`m.replace`) of an earlier message. Edits change the preview body
/// but must not reorder the inbox.
fn is_edit(raw: &serde_json::Value) -> bool {
    raw.pointer("/content/m.relates_to/rel_type")
        .and_then(|v| v.as_str())
        == Some("m.replace")
}

/// A bridge status notice (`m.notice` carrying the bridgev2 state blob). These
/// are gateway chatter, not a message from a person.
fn is_bridge_status_notice(raw: &serde_json::Value) -> bool {
    raw.get("type").and_then(|v| v.as_str()) == Some("m.room.message")
        && raw.pointer("/content/msgtype").and_then(|v| v.as_str()) == Some("m.notice")
        && (raw.pointer("/content/fi.mau.bridge_state").is_some()
            || raw.pointer("/content/com.beeper.bridge_state").is_some())
}

fn is_redacted(raw: &serde_json::Value) -> bool {
    raw.get("unsigned")
        .and_then(|u| u.get("redacted_because"))
        .is_some()
}

/// Newest timestamp (ms) that may move a chat in the inbox.
///
/// Only real messages count: `m.room.message` (except edits and bridge status
/// notices), `m.sticker`, and encrypted events that either decrypted to one of
/// those or are still undecryptable (they are an incoming message we cannot
/// read yet). State events, membership changes, receipts, reactions, redactions
/// and bridge metadata are ignored.
pub fn newest_message_ts(events: &[TimelineEvent]) -> i64 {
    events
        .iter()
        .rev()
        .find_map(|event| {
            let ts = event.timestamp.map(|t| u64::from(t.0) as i64)?;
            if let TimelineEventKind::UnableToDecrypt { .. } = &event.kind {
                // Cannot inspect the content; it is an incoming message.
                return Some(ts);
            }
            let raw = serde_json::to_value(event.kind.raw()).ok()?;
            if is_redaction(&raw)
                || is_redacted(&raw)
                || is_edit(&raw)
                || is_bridge_status_notice(&raw)
            {
                return None;
            }
            matches!(
                raw.get("type").and_then(|v| v.as_str()),
                Some("m.room.message" | "m.sticker")
            )
            .then_some(ts)
        })
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Local row cache (warm start)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    saved_at_ms: i64,
    rows: Vec<RoomRow>,
}

pub fn cache_path(config: &Config) -> PathBuf {
    config.data_dir.join("inbox-rows-v1.json")
}

/// Read cached rows. Corrupt/old caches are ignored (and redacted to a warning).
pub fn load_cache(path: &Path) -> Vec<RoomRow> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    match serde_json::from_str::<CacheFile>(&text) {
        Ok(file) if file.version == CACHE_VERSION => file.rows,
        // v2 sorted by the newest event of *any* kind (state, membership,
        // receipts, reactions, edits). Re-key rows to the newest real message
        // we know (the preview timestamp) and re-check rows with no preview so
        // the background fill can fill them. v2/v3 preview senders are raw
        // Matrix ids; migrate them out below.
        Ok(mut file) if file.version == 2 => {
            info!("migrating the inbox row cache from v2 to v4");
            for row in &mut file.rows {
                row.ts_ms = row.preview_ts_ms.unwrap_or(0).max(0);
                if row.preview.is_none() && !row.preview_utd {
                    row.preview_checked = false;
                }
            }
            migrate_raw_sender_ids(&mut file.rows);
            file.rows
        }
        // v3 stored the raw sender id in `preview_sender`; UIs prettified its
        // localpart, which turned `@signal_<uuid>` into UUID-looking labels.
        // Move it to `preview_sender_id` and clear the display name so the
        // resolver fills a real name (or `Someone`) instead.
        Ok(mut file) if file.version == 3 => {
            info!("migrating the inbox row cache from v3 to v4");
            migrate_raw_sender_ids(&mut file.rows);
            file.rows
        }
        Ok(file) => {
            warn!(
                version = file.version,
                "ignoring inbox row cache from another version"
            );
            Vec::new()
        }
        Err(e) => {
            warn!(%e, "ignoring unreadable inbox row cache");
            Vec::new()
        }
    }
}

/// Move legacy raw sender ids out of the display-name field. A stale UUID must
/// never survive in the warm cache.
fn migrate_raw_sender_ids(rows: &mut [RoomRow]) {
    for row in rows {
        if let Some(raw) = row.preview_sender.take()
            && row.preview_sender_id.is_none()
        {
            row.preview_sender_id = Some(raw);
        }
    }
}

/// Atomically write the row cache (0600 on unix; the data dir is 0700).
pub fn save_cache(path: &Path, rows: &[RoomRow]) -> Result<()> {
    let file = CacheFile {
        version: CACHE_VERSION,
        saved_at_ms: now_ms(),
        rows: rows.to_vec(),
    };
    let json = serde_json::to_vec(&file).context("serialising inbox row cache")?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &json).with_context(|| format!("writing {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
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

pub struct ClassicRoomList {
    client: Client,
    me: String,
    cache: PathBuf,
    known_bridges: Vec<String>,
    direct_rooms: HashSet<OwnedRoomId>,
    model: RoomListModel,
    options: ClassicOptions,
    /// Global profile display names learned from `GET /profile/{user}`, keyed by
    /// user id. The room member state store is always consulted first, so a
    /// later `m.room.member` update still wins.
    sender_profiles: std::sync::Mutex<HashMap<String, String>>,
}

impl ClassicRoomList {
    pub fn new(
        client: Client,
        config: &Config,
        known_bridges: Vec<String>,
        direct_rooms: HashSet<OwnedRoomId>,
    ) -> Self {
        let me = client
            .user_id()
            .map(ToString::to_string)
            .unwrap_or_default();
        Self {
            client,
            me,
            cache: cache_path(config),
            known_bridges,
            direct_rooms,
            model: RoomListModel::new(),
            options: ClassicOptions::default(),
            sender_profiles: std::sync::Mutex::new(HashMap::new()),
        }
    }

    pub fn with_options(mut self, options: ClassicOptions) -> Self {
        self.options = options;
        self
    }

    pub fn model(&self) -> &RoomListModel {
        &self.model
    }

    pub fn known_bridges(&self) -> &[String] {
        &self.known_bridges
    }

    /// Warm start: seed the model from the local row cache (no network, no store
    /// round-trips). Returns `Reset(rows)` when a cache exists.
    pub fn load_cached(&mut self) -> Vec<RoomDiff> {
        let rows = load_cache(&self.cache);
        if rows.is_empty() {
            return Vec::new();
        }
        info!(rows = rows.len(), "inbox rows restored from cache");
        self.model.seed(rows)
    }

    /// Rebuild every row from the local Matrix store (no network). Used at
    /// startup and after bridge/direct account-data changes.
    pub async fn reconcile_store(&mut self) -> Vec<RoomDiff> {
        let rooms: Vec<Room> = self
            .client
            .rooms()
            .into_iter()
            .filter(|room| matches!(room.state(), RoomState::Joined | RoomState::Invited))
            .collect();
        let live: HashSet<String> = rooms
            .iter()
            .map(|room| room.room_id().to_string())
            .collect();
        let mut rows = Vec::with_capacity(rooms.len());
        for chunk in rooms.chunks(8) {
            let futures = chunk.iter().map(|room| self.build_row(room, None));
            rows.extend(futures_util::future::join_all(futures).await);
        }
        let mut diffs = self.model.upsert(rows);
        let stale: Vec<String> = self
            .model
            .snapshot()
            .into_iter()
            .map(|row| row.room_id)
            .filter(|id| !live.contains(id))
            .collect();
        for id in stale {
            if let Some(diff) = self.model.remove(&id) {
                diffs.push(diff);
            }
        }
        // A preview restored from an older cache still has its raw sender id
        // but no display name. Resolve those from member state/profile without
        // refetching history, so a UUID never survives a warm start.
        let mut unresolved = Vec::new();
        for row in self.model.snapshot() {
            if !needs_sender_resolution(&row) {
                continue;
            }
            let Ok(room_id) = RoomId::parse(&row.room_id) else {
                continue;
            };
            let Some(room) = self.client.get_room(&room_id) else {
                continue;
            };
            let mut row = row;
            self.resolve_row_sender(&room, &mut row).await;
            unresolved.push(row);
        }
        if !unresolved.is_empty() {
            diffs.extend(self.model.upsert(unresolved));
        }
        self.persist();
        diffs
    }

    /// One read-only `/sync` request. Warm starts use the stored token, so this
    /// is incremental.
    ///
    /// The events are retained in the event cache before this returns: the sync
    /// token is shared with every other process that opens this store, so a
    /// caller that exits right after syncing must not leave the token ahead of
    /// what the timelines can show (see [`crate::eventcache`]).
    pub async fn sync_once(&mut self) -> Result<SyncOutcome> {
        let response =
            crate::eventcache::sync_once_retaining(&self.client, self.settings()).await?;
        let outcome = self.handle_response(&response).await;
        if !outcome.diffs.is_empty() {
            self.persist();
        }
        Ok(outcome)
    }

    pub fn settings(&self) -> SyncSettings {
        let mut filter = FilterDefinition::default();
        filter.room.timeline.limit = Some(self.options.timeline_limit.into());
        filter.room.state.lazy_load_options = LazyLoadOptions::Enabled {
            include_redundant_members: false,
        };
        // Needed so a room left elsewhere disappears from the inbox.
        filter.room.include_leave = true;
        let settings = SyncSettings::new()
            .timeout(self.options.sync_timeout)
            .ignore_timeout_on_first_sync(true)
            // A test build must not advertise the user as online.
            .set_presence(PresenceState::Offline)
            .filter(Filter::FilterDefinition(filter));
        if self.options.force_initial_sync {
            // Removing the stored token is not enough: the client keeps it in
            // memory after opening the store.
            settings.token(matrix_sdk::config::SyncToken::NoToken)
        } else {
            settings
        }
    }

    /// Rebuild the rooms present in one sync response and diff them in.
    pub async fn handle_response(&mut self, response: &SyncResponse) -> SyncOutcome {
        let mut outcome = SyncOutcome::default();

        // Global account data first: classification needs the current bridge
        // list, and the first sync may deliver it in the same batch.
        for raw in &response.account_data {
            let Ok(value) = serde_json::to_value(raw) else {
                continue;
            };
            let event_type = value.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let Some(content) = value.get("content") else {
                continue;
            };
            match event_type {
                BRIDGE_STATE_EVENT => {
                    if let Some(parsed) = parse_bridge_state(content) {
                        let inventory =
                            BridgeInventory::from_content(&parsed, BridgeStateSource::AccountData);
                        let ids = inventory.bridge_ids();
                        if ids != self.known_bridges {
                            self.known_bridges = ids;
                            outcome.needs_reconcile = true;
                        }
                        outcome.inventory = Some(inventory);
                    }
                }
                "m.direct" => {
                    if self.merge_direct_rooms(content) {
                        outcome.needs_reconcile = true;
                    }
                }
                _ => {}
            }
        }

        let mut rows = Vec::new();
        for (room_id, update) in &response.rooms.joined {
            let Some(room) = self.client.get_room(room_id) else {
                debug!(%room_id, "sync referenced an unknown room");
                continue;
            };
            rows.push(self.build_row(&room, Some(update)).await);
        }
        for (room_id, _) in &response.rooms.invited {
            if let Some(room) = self.client.get_room(room_id) {
                rows.push(self.build_row(&room, None).await);
            }
        }
        if !rows.is_empty() {
            debug!(
                rooms = rows.len(),
                names = ?rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
                "sync response rooms"
            );
        }
        // Compare before the model merges: `upsert` keeps the old row for a room
        // whose rebuild changed nothing, so an arrival is exactly "the newest
        // real message moved". The caller decides whether this response is live.
        outcome.arrivals = rows
            .iter()
            .filter_map(|row| arrival_from(self.model.get(&row.room_id), row))
            .collect();
        outcome.diffs = self.model.upsert(rows);
        if !outcome.diffs.is_empty() {
            debug!(changes = outcome.diffs.len(), "room list diff from sync");
        }
        for room_id in response.rooms.left.keys() {
            if let Some(diff) = self.model.remove(room_id.as_str()) {
                outcome.diffs.push(diff);
            }
        }
        outcome
    }

    fn merge_direct_rooms(&mut self, content: &serde_json::Value) -> bool {
        let Some(map) = content.as_object() else {
            return false;
        };
        let mut changed = false;
        for rooms in map.values() {
            let Some(list) = rooms.as_array() else {
                continue;
            };
            for id in list {
                let Some(text) = id.as_str() else {
                    continue;
                };
                if let Ok(room_id) = RoomId::parse(text)
                    && self.direct_rooms.insert(room_id)
                {
                    changed = true;
                }
            }
        }
        changed
    }

    /// Fetch a preview for the first screen of inbox rows that genuinely have
    /// no message in their sync window, and retry UTD previews whose keys may
    /// now be available. Read-only history GETs, bounded concurrency, only for
    /// visible (inbox) rows.
    ///
    /// A retry row first asks the key backup for its exact Megolm session
    /// (`GET /room_keys/keys/{room}/{session}`). If the backup does not have it,
    /// the row is marked `preview_key_missing` so later starts do not refetch
    /// history forever; an incoming room key clears that flag (see
    /// [`Self::retry_utd_previews`]).
    pub async fn prefetch_previews(&mut self, max: usize) -> Vec<RoomDiff> {
        let candidates: Vec<RoomRow> = self
            .model
            .snapshot()
            .into_iter()
            .filter(|row| row.in_inbox() && preview_needs_fetch(row))
            .take(max)
            .collect();
        if candidates.is_empty() {
            return Vec::new();
        }
        let concurrency = self.options.preview_concurrency.max(1);
        let mut updated = Vec::new();
        for chunk in candidates.chunks(concurrency) {
            let this: &ClassicRoomList = self;
            let futures = chunk.iter().map(|row| async move {
                let retry = row.preview_checked && row.preview_utd;
                let mut backup_missing = false;
                if retry && let Some(session_id) = row.preview_session_id.as_deref() {
                    match this.download_backup_key(&row.room_id, session_id).await {
                        BackupKey::Downloaded => {
                            debug!(room_id = %row.room_id, "room key pulled from the backup");
                        }
                        BackupKey::NotInBackup => backup_missing = true,
                        BackupKey::Error => {}
                    }
                }
                let preview = this.history_preview(&row.room_id).await;
                (row.clone(), preview, backup_missing)
            });
            let previews = futures_util::future::join_all(futures).await;
            for (mut row, preview, backup_missing) in previews {
                let retry = row.preview_checked && row.preview_utd;
                row.preview_checked = true;
                if let Some(preview) = preview {
                    apply_preview(&mut row, &preview);
                }
                // Rows restored from a v3 cache have an id but no display name;
                // resolve it once even when history did not change the preview.
                if let Ok(room_id) = RoomId::parse(&row.room_id)
                    && let Some(room) = self.client.get_room(&room_id)
                {
                    self.resolve_row_sender(&room, &mut row).await;
                }
                // The retry pass has done everything it can: asked the backup
                // for the exact session and refetched history. If the message is
                // still UTD, do not repeat this on every start. An incoming room
                // key clears the flag (retry_utd_previews).
                if retry && row.preview_utd {
                    row.preview_key_missing = true;
                }
                let _ = backup_missing;
                updated.push(row);
            }
        }
        let diffs = self.model.upsert(updated);
        if !diffs.is_empty() {
            info!(rows = diffs.len(), "inbox previews filled from history");
            self.persist();
        }
        diffs
    }

    /// A room key arrived (from the backup or from another own device such as
    /// Fractal). Re-derive previews for the affected rooms, including rows that
    /// were marked `preview_key_missing` before the key existed.
    async fn retry_utd_previews(&mut self, rooms: &[OwnedRoomId]) -> Vec<RoomDiff> {
        if rooms.is_empty() {
            return Vec::new();
        }
        let wanted: HashSet<&str> = rooms.iter().map(AsRef::as_ref).collect();
        let mut candidates: Vec<RoomRow> = self
            .model
            .snapshot()
            .into_iter()
            .filter(|row| {
                row.preview_utd && row.in_inbox() && wanted.contains(row.room_id.as_str())
            })
            .collect();
        if candidates.is_empty() {
            return Vec::new();
        }
        for row in &mut candidates {
            row.preview_key_missing = false;
        }
        let concurrency = self.options.preview_concurrency.max(1);
        let mut updated = Vec::new();
        for chunk in candidates.chunks(concurrency) {
            let this: &ClassicRoomList = self;
            let futures = chunk.iter().map(|row| async move {
                let preview = this.history_preview(&row.room_id).await;
                (row.clone(), preview)
            });
            let previews = futures_util::future::join_all(futures).await;
            for (mut row, preview) in previews {
                if let Some(preview) = preview {
                    apply_preview(&mut row, &preview);
                }
                row.preview_checked = true;
                if let Ok(room_id) = RoomId::parse(&row.room_id)
                    && let Some(room) = self.client.get_room(&room_id)
                {
                    self.resolve_row_sender(&room, &mut row).await;
                }
                updated.push(row);
            }
        }
        let diffs = self.model.upsert(updated);
        if !diffs.is_empty() {
            info!(
                rows = diffs.len(),
                "UTD previews retried after room keys arrived"
            );
            self.persist();
        }
        diffs
    }

    /// Ask the key backup for one Megolm session. Read-only (`GET
    /// /room_keys/keys/{room}/{session}`); importing the key mutates only the
    /// local crypto store, which is the same thing a timeline decryption does.
    async fn download_backup_key(&self, room_id: &str, session_id: &str) -> BackupKey {
        let backups = self.client.encryption().backups();
        if backups.state() != matrix_sdk::encryption::backups::BackupState::Enabled {
            return BackupKey::Error;
        }
        let Ok(room_id) = RoomId::parse(room_id) else {
            return BackupKey::Error;
        };
        match backups.download_room_key(&room_id, session_id).await {
            Ok(true) => BackupKey::Downloaded,
            Ok(false) => BackupKey::Error,
            Err(e) => {
                if e.client_api_error_kind()
                    == Some(&matrix_sdk::ruma::api::error::ErrorKind::NotFound)
                {
                    BackupKey::NotInBackup
                } else {
                    debug!(%e, "could not download a room key from the backup");
                    BackupKey::Error
                }
            }
        }
    }

    /// Long-running classic sync with restart/backoff. The token is persisted by
    /// matrix-sdk, so a restart resumes incrementally.
    pub async fn run<F>(mut self, mut emit: F)
    where
        F: FnMut(RoomListEvent) + Send,
    {
        // Subscribing the event cache is what makes this stream's events
        // durable: it retains them per room (~60 MB on a 245-room account) and
        // feeds every room's live timeline. The app subscribes before starting
        // this loop; doing it here too keeps any other caller of `run` correct.
        let _ = self.client.event_cache().subscribe();
        let mut backoff = Duration::from_secs(1);
        let mut first_batch = true;
        let mut last_warning: Option<Instant> = None;
        // Keys imported while the process runs: backup download or a forward
        // from another verified own device.
        let mut key_stream = self.client.encryption().room_keys_received_stream().await;

        loop {
            let settings = self.settings();
            // A stream generation starts with catch-up: everything in its first
            // response was sent while this process was not listening (cold
            // start, warm start after the app was closed, a reconnect after a
            // network drop or a server error), so it is not a new message and
            // must never notify. `arrivals_from` is the local time we went live;
            // a later response whose arrival is older than that is backlog the
            // server split across several responses.
            let mut baseline = true;
            let mut live_since_ms = 0;
            // Clone the client (Arc) so the stream's borrow does not block the
            // mutable row-list updates inside the loop.
            let client = self.client.clone();
            let mut stream = Box::pin(client.sync_stream(settings).await);
            let mut progressed = false;
            loop {
                // Room keys can arrive from the key backup or from another
                // verified own device (secret forwarding / m.room_key_request)
                // while /sync long-polls. Retry the affected UTD previews as
                // soon as they land instead of waiting for the next sync.
                let key_next = async {
                    match key_stream.as_mut() {
                        Some(keys) => keys.next().await,
                        None => {
                            futures_util::future::pending::<()>().await;
                            None
                        }
                    }
                };
                tokio::select! {
                    result = stream.next() => match result {
                        Some(Ok(response)) => {
                            progressed = true;
                            backoff = Duration::from_secs(1);
                            let outcome = self.handle_response(&response).await;
                            let catch_up = baseline;
                            if baseline {
                                baseline = false;
                                live_since_ms = now_ms();
                            }
                            if outcome.needs_reconcile {
                                let mut diffs = self.reconcile_store().await;
                                if !diffs.is_empty() {
                                    self.persist();
                                    emit(RoomListEvent::Diffs(std::mem::take(&mut diffs)));
                                }
                            }
                            if !outcome.diffs.is_empty() {
                                self.persist();
                                emit(RoomListEvent::Diffs(outcome.diffs));
                            }
                            if let Some(inventory) = outcome.inventory {
                                emit(RoomListEvent::Accounts(inventory));
                            }
                            // Arrivals last: the row each one names is already in
                            // the UI, so a click has somewhere to go.
                            let arrivals = live_arrivals(
                                outcome.arrivals,
                                catch_up,
                                live_since_ms,
                            );
                            if !arrivals.is_empty() {
                                emit(RoomListEvent::Arrived(arrivals));
                            }
                            if first_batch {
                                first_batch = false;
                                self.fill_previews(&mut emit).await;
                            }
                        }
                        Some(Err(e)) => {
                            let suppressed = last_warning.is_some_and(|t| t.elapsed() < Duration::from_secs(30));
                            if !suppressed {
                                warn!(%e, "classic /sync error; retrying with backoff");
                                emit(RoomListEvent::Warning(format!(
                                    "sync error ({e}); retrying in {}s",
                                    backoff.as_secs()
                                )));
                                last_warning = Some(Instant::now());
                            }
                            break;
                        }
                        None => break,
                    },
                    keys = key_next => {
                        let Some(Ok(keys)) = keys else {
                            // The import stream ended or lagged; keep syncing.
                            if keys.is_none() {
                                key_stream = None;
                            }
                            continue;
                        };
                        let mut rooms: Vec<OwnedRoomId> =
                            keys.into_iter().map(|key| key.room_id).collect();
                        rooms.sort();
                        rooms.dedup();
                        if !rooms.is_empty() {
                            let diffs = self.retry_utd_previews(&rooms).await;
                            if !diffs.is_empty() {
                                emit(RoomListEvent::Diffs(diffs));
                            }
                        }
                    }
                }
            }
            if !progressed {
                debug!("classic sync stream ended without a response; restarting");
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(60));
        }
    }

    /// Fill previews for inbox rows that have no message in their sync window.
    ///
    /// Runs after the first sync batch: the first screen is fetched immediately,
    /// then the rest in small batches with bounded concurrency. Progress is
    /// persisted (`preview_checked`), so this only happens once per room; later
    /// starts cost no history requests. Doing it before the long-running sync
    /// loop keeps `/sync` long-polls from being cancelled mid-request.
    async fn fill_previews<F>(&mut self, emit: &mut F)
    where
        F: FnMut(RoomListEvent),
    {
        let first = self.prefetch_previews(self.options.preview_rows).await;
        if !first.is_empty() {
            emit(RoomListEvent::Diffs(first));
        }
        loop {
            let diffs = self.prefetch_previews(16).await;
            if diffs.is_empty() {
                break;
            }
            emit(RoomListEvent::Diffs(diffs));
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    fn persist(&self) {
        if let Err(e) = save_cache(&self.cache, &self.model.snapshot()) {
            debug!(%e, "could not persist the inbox row cache");
        }
    }

    /// Fill `preview_sender` with a display name for a row, in Beeper's order:
    /// the room member in the state store, the `m.room.member` state event
    /// fetched on demand, Beeper's per-message profile, the global profile,
    /// then a neutral fallback. Never a raw id or UUID.
    async fn resolve_row_sender(&self, room: &Room, row: &mut RoomRow) {
        row.preview_sender = None;
        // DMs show the body alone; own messages use the `You:` prefix.
        if row.preview_own || row.chat_type == ChatType::Dm {
            return;
        }
        let Some(sender_id) = row.preview_sender_id.clone() else {
            return;
        };
        let name = self
            .resolve_sender_name(room, &sender_id, row.preview_sender_profile.as_deref())
            .await;
        row.preview_sender = Some(name);
    }

    async fn resolve_sender_name(
        &self,
        room: &Room,
        sender_id: &str,
        per_message: Option<&str>,
    ) -> String {
        if sender_id == self.me {
            return "You".to_owned();
        }
        let Ok(user_id) = UserId::parse(sender_id) else {
            return fallback_sender_name(sender_id);
        };

        // 1. The room member already in the state store (classic sync with
        //    lazy-loaded members usually has the timeline senders).
        let mut member = room
            .get_member_no_sync(&user_id)
            .await
            .ok()
            .flatten()
            .and_then(|member| member.display_name().map(str::to_owned));
        if member
            .as_deref()
            .is_none_or(|name| !is_displayable_name(name))
        {
            // 2. Fetch just this member's state event (read-only GET
            //    /rooms/{id}/state/m.room.member/{user}) when lazy loading left
            //    it out of the store. The state store cannot be populated from
            //    this response, so remember the result in this process.
            member = self
                .fetch_member_displayname(room, &user_id)
                .await
                .or(member);
        }
        if let Some(name) = member
            .as_deref()
            .map(str::trim)
            .filter(|name| is_displayable_name(name))
        {
            return name.to_owned();
        }

        // 3. Beeper bridgev2 per-message profile on the preview event.
        if let Some(name) = per_message
            .map(str::trim)
            .filter(|name| is_displayable_name(name))
        {
            return name.to_owned();
        }

        // 4. Global profile, cached for the process lifetime.
        if let Some(name) = self.sender_profiles.lock().unwrap().get(sender_id).cloned() {
            return name;
        }
        if let Some(name) = self.fetch_global_displayname(&user_id).await {
            self.sender_profiles
                .lock()
                .unwrap()
                .insert(sender_id.to_owned(), name.clone());
            return name;
        }

        // 5. Neutral fallback. A ghost/uuid localpart becomes `Someone`.
        pick_sender_name(sender_id, None, None, None)
    }

    /// Read-only `GET /rooms/{id}/state/m.room.member/{user}`.
    async fn fetch_member_displayname(&self, room: &Room, user_id: &UserId) -> Option<String> {
        use matrix_sdk::ruma::api::client::state::get_state_event_for_key;
        use matrix_sdk::ruma::events::StateEventType;

        let request = get_state_event_for_key::v3::Request::new(
            room.room_id().to_owned(),
            StateEventType::RoomMember,
            user_id.to_string(),
        );
        match self.client.send(request).await {
            Ok(response) => {
                serde_json::from_str::<serde_json::Value>(response.event_or_content.get())
                    .ok()
                    .and_then(|content| {
                        content
                            .get("displayname")
                            .and_then(|name| name.as_str())
                            .map(str::to_owned)
                    })
            }
            Err(e) => {
                debug!(%e, room_id = %room.room_id(), "member state for preview sender unavailable");
                None
            }
        }
    }

    /// Read-only `GET /profile/{user}`.
    async fn fetch_global_displayname(&self, user_id: &UserId) -> Option<String> {
        match self.client.account().fetch_user_profile_of(user_id).await {
            Ok(profile) => profile
                .data
                .get("displayname")
                .and_then(|name| name.as_str())
                .map(str::trim)
                .filter(|name| is_displayable_name(name))
                .map(str::to_owned),
            Err(e) => {
                debug!(%e, %user_id, "global profile for preview sender unavailable");
                None
            }
        }
    }

    async fn history_preview(&self, room_id: &str) -> Option<MessagePreview> {
        let room_id = RoomId::parse(room_id).ok()?;
        let room = self.client.get_room(&room_id)?;
        let mut options = matrix_sdk::room::MessagesOptions::backward();
        options.limit = 40u32.into();
        let messages = match room.messages(options).await {
            Ok(messages) => messages,
            Err(e) => {
                debug!(%e, %room_id, "could not fetch inbox preview history");
                return None;
            }
        };
        preview_from_events(&messages.chunk, &self.me)
    }

    async fn build_row(
        &self,
        room: &Room,
        update: Option<&matrix_sdk::sync::JoinedRoomUpdate>,
    ) -> RoomRow {
        let now = now_ms();
        let facts = room_facts(&self.client, room, &self.direct_rooms).await;
        let class = classify(&facts, &self.known_bridges, now);
        let caps = crate::features::room_capabilities(room).await;
        let name = display_name(&facts, room);
        // Beeper can send an encrypted avatar (`avatar_file`) instead of a
        // plain `avatar_url`; the encrypted one wins when both are present
        // because the plain URI then needs the file's key to decode.
        let avatar = match bridge_avatar(&facts) {
            Some(pick) => Some(pick),
            None => room_avatar(room).await,
        };
        let (avatar_url, avatar_file) = match avatar {
            Some(pick) => (Some(pick.mxc), pick.file),
            None => (None, None),
        };

        let preview = match update {
            Some(update) => preview_from_events(&update.timeline.events, &self.me)
                .or_else(|| latest_from_room(room, &self.me)),
            None => latest_from_room(room, &self.me),
        };
        // Only a real message moves a chat. The sync batch also carries state,
        // membership, receipts, reactions and edits; none of those may bump the
        // inbox row (Beeper ordering).
        let message_ts = update
            .map(|u| newest_message_ts(&u.timeline.events))
            .unwrap_or(0);
        let ts_ms = message_ts.max(preview.as_ref().and_then(|p| p.sort_ts_ms).unwrap_or(0));

        let mut row = RoomRow {
            room_id: facts.room_id.clone(),
            name,
            network: class.network.clone(),
            network_display: class.network_display.clone(),
            avatar_url,
            avatar_file,
            chat_type: class.chat_type,
            is_space: class.chat_type == ChatType::Space,
            hidden: class.hidden,
            members: facts.joined_members.max(1) as u32,
            member_names: facts
                .members
                .iter()
                .filter(|member| !member.is_self)
                .filter_map(|member| member.display_name.clone())
                .filter(|name| !name.trim().is_empty())
                .take(5)
                .collect(),
            ts_ms,
            preview: None,
            preview_sender: None,
            preview_sender_id: None,
            preview_sender_profile: None,
            preview_own: false,
            preview_utd: false,
            preview_session_id: None,
            preview_key_missing: false,
            preview_deleted: false,
            preview_decrypted: false,
            preview_ts_ms: None,
            preview_checked: false,
            unread_messages: class.inbox.unread_messages.min(u32::MAX as u64) as u32,
            highlights: class.inbox.highlights.min(u32::MAX as u64) as u32,
            marked_unread: class.inbox.marked_unread,
            pinned: class.inbox.pinned,
            pin_order: class.inbox.pin_order,
            muted: class.inbox.muted,
            archived: class.inbox.archived,
            low_priority: class.inbox.low_priority,
            caps,
        };
        if let Some(preview) = preview {
            apply_preview(&mut row, &preview);
        }
        self.resolve_row_sender(room, &mut row).await;
        row
    }
}

/// Result of an on-demand key-backup lookup for one UTD preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BackupKey {
    Downloaded,
    NotInBackup,
    Error,
}

/// Does this inbox row need a history fetch now?
///
/// Unchecked rows do (first paint). A UTD row is retried only when it has a
/// Megolm session id and the backup has not already said that session is
/// absent; an incoming key clears `preview_key_missing` and retries it again.
fn preview_needs_fetch(row: &RoomRow) -> bool {
    if !row.preview_checked {
        return true;
    }
    row.preview_utd && !row.preview_key_missing && row.preview_session_id.is_some()
}

fn apply_preview(row: &mut RoomRow, preview: &MessagePreview) {
    row.preview_checked = true;
    row.preview_utd = preview.utd;
    row.preview_session_id = preview.session_id.clone();
    if !preview.utd {
        // A decrypted preview means the key is here now, whatever the backup
        // said earlier.
        row.preview_key_missing = false;
    }
    row.preview_deleted = preview.deleted;
    row.preview_decrypted = preview.decrypted;
    row.preview_sender_id = preview.sender.clone();
    row.preview_sender_profile = preview.sender_name.clone();
    // Filled by the async resolver (`resolve_row_sender`). Never fall back to
    // the raw id here: the UI would have to prettify it again.
    row.preview_sender = None;
    row.preview_own = preview.own;
    row.preview_ts_ms = preview.ts_ms;
    row.preview = if preview.utd {
        None
    } else if preview.body.is_empty() {
        None
    } else {
        Some(preview.body.clone())
    };
    if let Some(ts) = preview.sort_ts_ms {
        row.ts_ms = row.ts_ms.max(ts);
    }
}

fn latest_from_room(room: &Room, me: &str) -> Option<MessagePreview> {
    match room.latest_event() {
        LatestEventValue::Remote(event) => preview_from_event(&event, me),
        _ => None,
    }
}

/// A cached row has a preview sender id but no resolved display name.
fn needs_sender_resolution(row: &RoomRow) -> bool {
    !row.preview_own
        && row.chat_type != ChatType::Dm
        && row.preview_sender.is_none()
        && row.preview_sender_id.is_some()
        && row.has_preview()
}

/// A chat avatar: a plain `mxc://` URI or an encrypted `avatar_file`.
#[derive(Debug, Clone, PartialEq)]
struct AvatarPick {
    mxc: String,
    /// Verbatim `EncryptedFileInfo` when the avatar is encrypted.
    file: Option<serde_json::Value>,
}

/// Choose the avatar described by an `avatar_url` / `avatar_file` pair.
///
/// An `avatar_file` wins over a plain `avatar_url`: when both are present the
/// URL is the same blob and only the file carries the key, so fetching the URL
/// alone would paint ciphertext. A file without its own `url` falls back to the
/// sibling URL (the `file` + `url` shape `m.room.avatar` uses).
fn pick_avatar(url: Option<&str>, file: Option<&serde_json::Value>) -> Option<AvatarPick> {
    let non_empty = |value: &str| !value.trim().is_empty();
    if let Some(file) = file.filter(|file| file.is_object()) {
        let file_url = file.get("url").and_then(|url| url.as_str());
        if let Some(mxc) = file_url.or(url).filter(|mxc| non_empty(mxc)) {
            return Some(AvatarPick {
                mxc: mxc.to_owned(),
                file: Some(file.clone()),
            });
        }
    }
    url.filter(|url| non_empty(url)).map(|mxc| AvatarPick {
        mxc: mxc.to_owned(),
        file: None,
    })
}

/// The room's avatar, including an encrypted `m.room.avatar` `file` /
/// `avatar_file` that the typed SDK accessor drops. Falls back to the cached
/// plain URI when the state read yields nothing.
async fn room_avatar(room: &Room) -> Option<AvatarPick> {
    use matrix_sdk::ruma::events::StateEventType;

    if let Ok(events) = room.get_state_events(StateEventType::RoomAvatar).await {
        for raw in events {
            let Ok(value) = serde_json::to_value(&raw) else {
                continue;
            };
            let Some(content) = value.get("content") else {
                continue;
            };
            let pick = pick_avatar(
                content.get("url").and_then(|url| url.as_str()),
                content.get("avatar_file").or_else(|| content.get("file")),
            );
            if pick.is_some() {
                return pick;
            }
        }
    }
    room.avatar_url().map(|url| AvatarPick {
        mxc: url.to_string(),
        file: None,
    })
}

fn bridge_avatar(facts: &RoomFacts) -> Option<AvatarPick> {
    let channel = facts.bridge.as_ref().and_then(|b| b.channel.as_ref())?;
    pick_avatar(channel.avatar_url.as_deref(), channel.avatar_file.as_ref())
}

/// Beeper's canonical name: bridge remote name, then `m.room.name`, then a
/// human member for DMs where Matrix would render "X and N others".
fn display_name(facts: &RoomFacts, room: &Room) -> String {
    let bridge_name = facts
        .bridge
        .as_ref()
        .and_then(|b| b.channel.as_ref())
        .and_then(|c| c.displayname.clone())
        .filter(|name| !name.trim().is_empty());
    let mut name = bridge_name
        .or_else(|| facts.name.clone())
        .or_else(|| room.cached_display_name().map(|n| n.to_string()));
    if name.as_deref().is_none_or(|n| n.ends_with("others"))
        && let Some(member_name) = facts
            .members
            .iter()
            .filter(|m| !m.is_self && !looks_like_service_user(&m.user_id))
            .find_map(|m| m.display_name.clone())
    {
        name = Some(member_name);
    }
    name.filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| facts.room_id.clone())
}

// ---------------------------------------------------------------------------
// Small helpers for callers
// ---------------------------------------------------------------------------

impl RoomDiff {
    /// Number of rows in this diff (for logs/tests).
    pub fn len(&self) -> usize {
        match self {
            RoomDiff::Reset(rows) => rows.len(),
            RoomDiff::Added(_) | RoomDiff::Updated(_) | RoomDiff::Removed { .. } => 1,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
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
mod preview_retry_tests {
    use super::*;

    pub(super) fn row(
        utd: bool,
        checked: bool,
        session: Option<&str>,
        key_missing: bool,
    ) -> RoomRow {
        RoomRow {
            room_id: "!r:beeper.local".to_owned(),
            name: "Room".to_owned(),
            network: Some("whatsapp".to_owned()),
            network_display: None,
            avatar_url: None,
            avatar_file: None,
            chat_type: ChatType::Dm,
            is_space: false,
            hidden: false,
            members: 2,
            member_names: Vec::new(),
            ts_ms: 1,
            preview: None,
            preview_sender: None,
            preview_sender_id: None,
            preview_sender_profile: None,
            preview_own: false,
            preview_utd: utd,
            preview_session_id: session.map(str::to_owned),
            preview_key_missing: key_missing,
            preview_deleted: false,
            preview_decrypted: false,
            preview_ts_ms: None,
            preview_checked: checked,
            unread_messages: 0,
            highlights: 0,
            marked_unread: false,
            pinned: false,
            pin_order: None,
            muted: false,
            archived: false,
            low_priority: false,
            caps: RoomCapabilities::default(),
        }
    }

    #[test]
    fn v2_cache_migrates_to_message_timestamps() {
        let dir = std::env::temp_dir().join(format!("booplet-cache-v2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("inbox-rows-v1.json");

        let mut bumped = row(false, true, None, false);
        bumped.ts_ms = 9_000; // a state event had bumped the old key
        bumped.preview = Some("hello".to_owned());
        bumped.preview_ts_ms = Some(1_000);

        let mut empty = row(false, true, None, false);
        empty.room_id = "!empty:beeper.local".to_owned();
        empty.ts_ms = 5_000;
        empty.preview = None;
        empty.preview_ts_ms = None;

        let file = CacheFile {
            version: 2,
            saved_at_ms: 0,
            rows: vec![bumped, empty],
        };
        std::fs::write(&path, serde_json::to_vec(&file).unwrap()).expect("write cache");
        let rows = load_cache(&path);
        assert_eq!(rows[0].ts_ms, 1_000, "v2 sort key becomes the message time");
        assert!(rows[0].preview_checked);
        assert_eq!(rows[1].ts_ms, 0, "no message means no sort timestamp");
        assert!(!rows[1].preview_checked, "empty rows are rechecked");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn a_fresh_row_is_fetched_and_a_checked_plain_row_is_not() {
        assert!(preview_needs_fetch(&row(false, false, None, false)));
        assert!(!preview_needs_fetch(&row(false, true, None, false)));
    }

    #[test]
    fn a_utd_row_with_a_session_is_retried_once() {
        assert!(preview_needs_fetch(&row(
            true,
            true,
            Some("session"),
            false
        )));
        // The backup did not have the key; do not refetch on every start.
        assert!(!preview_needs_fetch(&row(
            true,
            true,
            Some("session"),
            true
        )));
        // A UTD without a session id cannot be requested from the backup.
        assert!(!preview_needs_fetch(&row(true, true, None, false)));
    }

    #[test]
    fn a_decrypted_preview_clears_the_missing_key_marker() {
        let mut r = row(true, true, Some("session"), true);
        let preview = MessagePreview {
            body: "hello".to_owned(),
            sender: None,
            sender_name: None,
            own: false,
            utd: false,
            session_id: None,
            deleted: false,
            decrypted: true,
            ts_ms: Some(1),
            sort_ts_ms: Some(1),
        };
        apply_preview(&mut r, &preview);
        assert!(!r.preview_utd);
        assert!(!r.preview_key_missing);
        assert_eq!(r.preview.as_deref(), Some("hello"));
    }

    const GHOST: &str = "@signal_c7975360-26a0-4f64-a51d-737534d3bb21:beeper.local";

    #[test]
    fn sender_resolution_order_prefers_member_then_per_message_then_profile() {
        assert_eq!(
            pick_sender_name(GHOST, Some("Sheila"), Some("Event Name"), Some("Global")),
            "Sheila"
        );
        assert_eq!(
            pick_sender_name(GHOST, None, Some("Event Name"), Some("Global")),
            "Event Name"
        );
        assert_eq!(
            pick_sender_name(GHOST, None, None, Some("Global")),
            "Global"
        );
    }

    #[test]
    fn a_ghost_sender_never_produces_a_uuid_label() {
        // A bridge that stored the UUID as the member displayname must not win.
        assert_eq!(
            pick_sender_name(
                GHOST,
                Some("c7975360-26a0-4f64-a51d-737534d3bb21"),
                None,
                None
            ),
            "Someone"
        );
        assert_eq!(pick_sender_name(GHOST, None, None, None), "Someone");
        // Even a stale raw id in the display field is sanitised at format time.
        assert_eq!(
            preview_line("She…", Some(GHOST), false, ChatType::Group),
            "Someone: She…"
        );
        // A spaced/title-cased UUID (what the old code produced) is opaque too.
        assert_eq!(
            pick_sender_name(
                GHOST,
                Some("C7975360 26a0 4f64 A51d 737534d3bb21"),
                None,
                None
            ),
            "Someone"
        );
    }

    #[test]
    fn dms_have_no_sender_prefix_but_own_messages_do() {
        assert_eq!(
            preview_line("Dinner at 7", Some("Sheila"), false, ChatType::Dm),
            "Dinner at 7"
        );
        assert_eq!(
            preview_line("Dinner at 7", None, true, ChatType::Dm),
            "You: Dinner at 7"
        );
        assert_eq!(
            preview_line("See you", Some("Sheila"), false, ChatType::Group),
            "Sheila: See you"
        );
        assert_eq!(
            preview_line("See you", None, true, ChatType::Group),
            "You: See you"
        );
    }

    #[test]
    fn a_v3_cache_sender_id_is_moved_out_of_the_display_name() {
        let dir = std::env::temp_dir().join(format!("booplet-cache-v3-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("inbox-rows-v1.json");

        let mut ghost_row = row(false, true, None, false);
        ghost_row.preview = Some("She…".to_owned());
        ghost_row.preview_sender = Some(GHOST.to_owned());
        ghost_row.chat_type = ChatType::Group;
        let file = CacheFile {
            version: 3,
            saved_at_ms: 0,
            rows: vec![ghost_row],
        };
        std::fs::write(&path, serde_json::to_vec(&file).unwrap()).expect("write cache");
        let rows = load_cache(&path);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].preview_sender_id.as_deref(),
            Some(GHOST),
            "the raw id is kept for resolution"
        );
        assert_eq!(
            rows[0].preview_sender, None,
            "no UUID can survive as a display label"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod avatar_tests {
    use super::*;
    use serde_json::json;

    /// A `avatar_file` fixture in the wire shape Beeper sends
    /// (`EncryptedFileInfo` = `EncryptedFile` plus its own `url`).
    fn avatar_file() -> serde_json::Value {
        json!({
            "url": "mxc://beeper.com/encrypted-avatar",
            "key": {
                "kty": "oct",
                "key_ops": ["encrypt", "decrypt"],
                "alg": "A256CTR",
                "k": "b64keymaterial",
                "ext": true
            },
            "iv": "b64iv",
            "hashes": { "sha256": "b64hash" },
            "v": "v2"
        })
    }

    #[test]
    fn a_plain_avatar_url_is_a_plain_pick() {
        let pick = pick_avatar(Some("mxc://beeper.com/plain"), None).expect("plain avatar");
        assert_eq!(pick.mxc, "mxc://beeper.com/plain");
        assert_eq!(pick.file, None);
    }

    #[test]
    fn an_encrypted_avatar_file_supplies_its_own_mxc() {
        let file = avatar_file();
        let pick = pick_avatar(None, Some(&file)).expect("encrypted avatar");
        assert_eq!(pick.mxc, "mxc://beeper.com/encrypted-avatar");
        assert_eq!(
            pick.file.as_ref(),
            Some(&file),
            "the verbatim file is carried for decryption"
        );
    }

    #[test]
    fn an_encrypted_file_wins_over_a_sibling_plain_url() {
        // When both are present the URL points at the same (encrypted) blob;
        // fetching it without the file's key would paint ciphertext.
        let file = avatar_file();
        let pick = pick_avatar(Some("mxc://beeper.com/plain"), Some(&file))
            .expect("encrypted avatar wins");
        assert_eq!(pick.mxc, "mxc://beeper.com/encrypted-avatar");
        assert!(pick.file.is_some());
    }

    #[test]
    fn a_file_without_a_url_borrows_the_sibling_url() {
        // `m.room.avatar` can put the mxc in `url` and only the key in `file`.
        let key_only = json!({
            "key": { "kty": "oct", "alg": "A256CTR", "k": "b64key", "ext": true },
            "iv": "b64iv",
            "hashes": { "sha256": "b64hash" },
            "v": "v2"
        });
        let pick = pick_avatar(Some("mxc://beeper.com/shared"), Some(&key_only)).expect("pick");
        assert_eq!(pick.mxc, "mxc://beeper.com/shared");
        assert!(pick.file.is_some());
    }

    #[test]
    fn empty_or_malformed_avatars_are_ignored() {
        assert_eq!(pick_avatar(None, None), None);
        assert_eq!(pick_avatar(Some("  "), None), None);
        assert_eq!(pick_avatar(None, Some(&json!("not-an-object"))), None);
        assert_eq!(
            pick_avatar(None, Some(&json!({"url": ""}))),
            None,
            "a file without a usable mxc is not an avatar"
        );
    }

    #[test]
    fn an_encrypted_avatar_survives_the_row_cache() {
        let mut cached = super::preview_retry_tests::row(false, true, None, false);
        cached.avatar_url = Some("mxc://beeper.com/encrypted-avatar".to_owned());
        cached.avatar_file = Some(avatar_file());

        let json = serde_json::to_value(&cached).expect("serialise row");
        let restored: RoomRow = serde_json::from_value(json).expect("deserialise row");
        assert_eq!(restored.avatar_url, cached.avatar_url);
        assert_eq!(restored.avatar_file, cached.avatar_file);
    }

    #[test]
    fn an_older_cache_row_without_avatar_file_still_loads() {
        let mut old =
            serde_json::to_value(super::preview_retry_tests::row(false, true, None, false))
                .expect("row json");
        old.as_object_mut()
            .expect("row object")
            .remove("avatar_file");
        let restored: RoomRow = serde_json::from_value(old).expect("old row loads");
        assert_eq!(restored.avatar_file, None);
    }

    #[test]
    fn merge_keeps_a_cached_encrypted_avatar_when_the_update_has_none() {
        let mut cached = super::preview_retry_tests::row(false, true, None, false);
        cached.avatar_url = Some("mxc://beeper.com/encrypted-avatar".to_owned());
        cached.avatar_file = Some(avatar_file());
        let fresh = super::preview_retry_tests::row(false, true, None, false);

        let merged = fresh.merge(&cached);
        assert_eq!(merged.avatar_url, cached.avatar_url);
        assert_eq!(merged.avatar_file, cached.avatar_file);
    }
}
