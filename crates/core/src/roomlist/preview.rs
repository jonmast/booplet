//! Message-preview extraction and the warm-preview fill (booplet-8zm).
//!
//! Plain values only: the inbox row's newest-message preview, its sender name
//! and the timestamp that may move the chat. The driver calls the fill helpers
//! after a row is built; the pure extraction is fixture-tested on its own.

use super::*;
use crate::util::{fallback_sender_name, is_displayable_name, preview_body};
use matrix_sdk::Room;
use matrix_sdk::deserialized_responses::{TimelineEvent, TimelineEventKind};
use matrix_sdk_base::latest_event::LatestEventValue;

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

/// Result of an on-demand key-backup lookup for one UTD preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BackupKey {
    Downloaded,
    NotInBackup,
    Error,
}

/// Does this inbox row need a history fetch now?
///
/// Unchecked rows do (first paint). A UTD row is retried only when it has a
/// Megolm session id and the backup has not already said that session is
/// absent; an incoming key clears `preview_key_missing` and retries it again.
pub(super) fn preview_needs_fetch(row: &RoomRow) -> bool {
    if !row.preview_checked {
        return true;
    }
    row.preview_utd && !row.preview_key_missing && row.preview_session_id.is_some()
}

pub(super) fn apply_preview(row: &mut RoomRow, preview: &MessagePreview) {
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

pub(super) fn latest_from_room(room: &Room, me: &str) -> Option<MessagePreview> {
    match room.latest_event() {
        LatestEventValue::Remote(event) => preview_from_event(&event, me),
        _ => None,
    }
}
