//! Every account write the write build offers (feature `live-write`, off by
//! default): messages, replies, attachments, reactions, edits and redactions of
//! your own messages, typing notices, read receipts/read markers, the Beeper
//! inbox writes (archive, pin, mute, mark unread), and leaving a room.
//!
//! This is the Rune port's equivalent of the retired GTK app's write module, and
//! the only module in `ui-model`/`ui-rune` that may call a Matrix mutating API.
//! `scripts/check-readonly.sh` enforces both halves: the forbidden APIs cannot
//! appear anywhere else, and the whole module is compiled only when the
//! off-by-default `live-write` feature is on.
//!
//! The typed surface is [`send_text`], [`send_reply`], [`send_attachment`],
//! [`forward`], [`react`], [`retry`], [`edit_message`], [`redact_message`], [`mark_read`],
//! [`set_typing`], the inbox writers ([`set_archived`], [`set_pinned`],
//! [`set_low_priority`], [`set_muted`], [`set_marked_unread`]), [`leave_room`],
//! [`create_dm`] (the new-chat dialog's bridge call), [`resume_pending_sends`]
//! (the startup re-activation of the SDK's persisted queue) and the [`Outbox`]
//! that remembers the `SendHandle` behind a local echo.
//! Every write names exactly the event, room or account-data key the user acted
//! on; nothing here walks the room to mutate other rows.
//!
//! Edits and redactions are restricted to the account's own messages: the
//! timeline lookup compares the item's sender with the signed-in user id and
//! refuses anything else before a request is made. The reaction half is
//! Matrix's own aggregation toggle: it finds the account's reaction by (target
//! event, key, own user id) and either sends one `m.reaction` annotation or
//! redacts **that reaction event**.
//!
//! The attachment path fetches the homeserver's `m.upload.size` before the
//! bytes leave the process: an over-budget file is refused locally, with no
//! upload request, and the UI keeps the staged row.
//!
//! The echo itself is matrix-sdk-ui's: `send` appends a pending item to the
//! open timeline, moves it to `Sent` when the homeserver returns an event id
//! and to `SendingFailed` on a permanent error. `live.rs` already streams
//! those items to the UI as `BackendEvent::TimelineChanges`, so the timeline
//! shows `Sending → Sent → Failed` without a second copy of the message. The
//! attachment is queued the same way (`use_send_queue`), so it has one local
//! echo and one `SendHandle` to retry.
//!
//! The queue is the SDK's, and it is durable: the SQLite state store keeps
//! every queued/failed request (and a pending upload's bytes in the media
//! cache), so [`resume_pending_sends`] at session start delivers what a
//! previous run queued, in order and with the same transaction ids. A failed
//! send reopens as a failed local echo in its chat; `note_echoes` registers its
//! handle and [`retry`] unwedges it in place. Nothing here writes a second
//! journal that could disagree with the SDK's after a crash.
//!
//! Nothing here talks to a homeserver by itself; the tests use matrix-sdk's
//! in-process mock homeserver (`MatrixMockServer`, wiremock), never an account.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use matrix_sdk::room::edit::EditedContent;
use matrix_sdk::room::reply::{EnforceThread, Reply};
use matrix_sdk::room::{Receipts, Room};
use matrix_sdk::ruma::api::client::push::{delete_pushrule, set_pushrule, set_pushrule_enabled};
use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::ruma::events::Mentions;
use matrix_sdk::ruma::events::room::message::{
    AddMentions, MessageType, RoomMessageEventContent, RoomMessageEventContentWithoutRelation,
    TextMessageEventContent,
};
use matrix_sdk::ruma::events::tag::{TagInfo, TagName};
use matrix_sdk::ruma::events::{AnyRoomAccountDataEventContent, RoomAccountDataEventType};
use matrix_sdk::ruma::push::{NewPushRule, NewSimplePushRule, RuleKind};
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{OwnedEventId, OwnedUserId};
use matrix_sdk::send_queue::SendHandle;
use matrix_sdk_ui::timeline::{AttachmentConfig, AttachmentSource, Timeline, TimelineEventItemId};
use serde_json::json;

/// Matrix's body budget for one `m.room.message` (characters, not bytes). The
/// composer already refuses past this; the transport refuses too, so a bug in
/// the UI cannot queue a body the homeserver would reject.
pub const MAX_BODY_CHARS: usize = 65_536;

/// Why a send could not reach the queue (or could not be retried).
///
/// The message is for the diagnostics line, never the chat: the UI shows a
/// fixed toast and does not print server text into the timeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendError {
    message: String,
}

impl SendError {
    fn new(message: impl Into<String>) -> SendError {
        SendError {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SendError {}

/// The room's live `com.beeper.room_features` capabilities.
///
/// Every write re-reads the event from local state instead of trusting the
/// inbox row the UI clicked: the row is a cache, and this path is the guarantee
/// that an unsupported action is never queued, even if the UI offered it.
async fn capabilities(timeline: &Timeline) -> booplet_core::features::RoomCapabilities {
    booplet_core::features::room_capabilities(timeline.room()).await
}

/// Send `body` as an `m.room.message`/`m.text`.
///
/// Returns matrix-sdk's send handle. The timeline's local echo for this message
/// exposes the same handle (`EventTimelineItem::local_echo_send_handle`), which
/// is how [`Outbox`] learns the transaction id behind a failed bubble.
pub async fn send_text(timeline: &Timeline, body: &str) -> Result<SendHandle, SendError> {
    check_body(body)?;
    if !capabilities(timeline).await.text {
        return Err(SendError::new("this chat does not accept text messages"));
    }
    let content = RoomMessageEventContentWithoutRelation::new(MessageType::Text(
        TextMessageEventContent::plain(body.to_owned()),
    ));
    timeline
        .send(RoomMessageEventContent::from(content).into())
        .await
        .map_err(|e| SendError::new(format!("send: {e}")))
}

/// Send `body` as a reply to `in_reply_to`.
///
/// matrix-sdk's reply builder produces the canonical
/// `m.relates_to.m.in_reply_to` relation plus the spec's rich-reply fallback;
/// the reply target's thread relationship is preserved by the SDK.
pub async fn send_reply(
    timeline: &Timeline,
    body: &str,
    in_reply_to: &str,
) -> Result<SendHandle, SendError> {
    check_body(body)?;
    if !capabilities(timeline).await.reply {
        return Err(SendError::new("this chat does not accept replies"));
    }
    let event_id = OwnedEventId::try_from(in_reply_to)
        .map_err(|_| SendError::new("the reply target is not an event id"))?;
    let content = RoomMessageEventContentWithoutRelation::new(MessageType::Text(
        TextMessageEventContent::plain(body.to_owned()),
    ));
    timeline
        .send_reply(content, event_id)
        .await
        .map_err(|e| SendError::new(format!("reply: {e}")))
}

/// One outgoing message's text content and its `m.mentions`.
///
/// A mention is the pair bridgev2's connectors read: `formatted_body` with a
/// `matrix.to` user anchor, and `m.mentions.user_ids` naming the same id. The
/// room's `com.beeper.room_features` gates the rich shape on
/// `formatting.user_link`; a bridge that does not advertise it (GMessages/SMS
/// reads only `body`) gets the plain body with the display names, so the
/// message still arrives and the mention degrades instead of being refused.
///
/// A pill whose id the server would reject is not a mention; without at least
/// one valid id the plain body is the honest event. Every rich-text write
/// ([`send_outgoing`], an attachment caption, [`edit_message`]) builds its
/// content here, so all of them carry the same pair.
fn outgoing_text(
    outgoing: &crate::backend::Outgoing,
    caps: &booplet_core::features::RoomCapabilities,
) -> (TextMessageEventContent, Option<Mentions>) {
    let ids: Vec<OwnedUserId> = outgoing
        .user_ids()
        .iter()
        .filter_map(|id| OwnedUserId::try_from(id.as_str()).ok())
        .collect();
    if ids.is_empty() || !caps.formatting.user_link {
        return (TextMessageEventContent::plain(outgoing.body.clone()), None);
    }
    let html = booplet_core::mentions::formatted_body(&outgoing.body, &outgoing.pills);
    (
        TextMessageEventContent::html(outgoing.body.clone(), html),
        Some(Mentions::with_user_ids(ids)),
    )
}

/// Send a composed message, with mention pills, as one `m.room.message`.
///
/// The reply relation, when present, is matrix-sdk's own rich-reply builder so
/// the spec's fallback quote and
/// `m.relates_to.m.in_reply_to` are identical to [`send_reply`]'s. Its
/// `AddMentions::No` keeps the reply's implicit sender mention from
/// re-triggering a notification a second time; the explicit `m.mentions` above
/// is ours.
pub async fn send_outgoing(
    timeline: &Timeline,
    outgoing: &crate::backend::Outgoing,
) -> Result<SendHandle, SendError> {
    check_body(&outgoing.body)?;
    let caps = capabilities(timeline).await;
    if !caps.text {
        return Err(SendError::new("this chat does not accept text messages"));
    }
    let (text, mentions) = outgoing_text(outgoing, &caps);
    let mut content = RoomMessageEventContentWithoutRelation::new(MessageType::Text(text));
    content.mentions = mentions;
    let content = match outgoing.reply_to.as_deref() {
        Some(in_reply_to) => {
            if !caps.reply {
                return Err(SendError::new("this chat does not accept replies"));
            }
            let event_id = OwnedEventId::try_from(in_reply_to)
                .map_err(|_| SendError::new("the reply target is not an event id"))?;
            let reply = Reply {
                event_id,
                enforce_thread: EnforceThread::MaybeThreaded,
                add_mentions: AddMentions::No,
            };
            timeline
                .room()
                .make_reply_event(content, reply)
                .await
                .map_err(|e| SendError::new(format!("reply: {e}")))?
        }
        None => RoomMessageEventContent::from(content),
    };
    timeline
        .send(content.into())
        .await
        .map_err(|e| SendError::new(format!("send: {e}")))
}

/// Forward one message's sanitized content into `room`.
///
/// The content keeps the source event's `url`/`file` and `info`, so the target
/// event names the **same** homeserver blob: nothing is downloaded, decrypted or
/// uploaded. Element Web forwards the same way (a shallow content copy minus
/// `m.relates_to`); the bridge then fetches the blob from the local homeserver
/// and hands it to the remote network.
///
/// The target room's `com.beeper.room_features` is re-read here, so a stale
/// picker row cannot post a media type the bridge rejects. `send_raw` is used
/// deliberately: the shaped JSON is the event (an unknown newer field in `info`
/// must travel, not be dropped by a typed round-trip), while matrix-sdk still
/// encrypts it when the room is encrypted.
pub async fn forward(
    room: &Room,
    forward: &crate::forward::ForwardContent,
) -> Result<(), SendError> {
    let caps = booplet_core::features::room_capabilities(room).await;
    if let Some(reason) = forward.block(&caps) {
        return Err(SendError::new(reason));
    }
    room.send_raw(&forward.event_type, &forward.content)
        .await
        .map(|_event_id| ())
        .map_err(|e| SendError::new(format!("forward: {e}")))
}

/// One file the user picked, dropped or pasted, ready for the queue.
///
/// Exactly one of `path`/`bytes` is set: a picked or dropped file is read at
/// send time, a pasted PNG travels as bytes. The caption is the composer's
/// draft as an [`Outgoing`](crate::backend::Outgoing) (body plus mention pill
/// ranges); its `reply_to` is unused — the media event's reply relation is
/// `in_reply_to`. `txn` is the UI's transaction id so the local echo, the HTTP
/// path id and the retry all name the same attempt.
#[derive(Clone, Copy, Debug)]
pub struct Upload<'a> {
    pub name: &'a str,
    pub mime: &'a str,
    pub path: Option<&'a Path>,
    pub bytes: Option<&'a [u8]>,
    pub caption: Option<&'a crate::backend::Outgoing>,
    pub in_reply_to: Option<&'a str>,
    pub txn: &'a str,
}

impl Upload<'_> {
    /// The bytes this upload would send, read from disk for a picked file.
    fn data(&self) -> Result<Vec<u8>, SendError> {
        match (self.path, self.bytes) {
            (_, Some(bytes)) => Ok(bytes.to_vec()),
            (Some(path), None) => {
                std::fs::read(path).map_err(|e| SendError::new(format!("read attachment: {e}")))
            }
            (None, None) => Err(SendError::new("the attachment has no data")),
        }
    }
}

/// Send one attachment, with an optional caption, as the room's media event.
///
/// The size gate runs **before** the upload: the client asks the homeserver for
/// its `m.upload.size` (the same value the UI staged against, cached by
/// matrix-sdk) and refuses a larger file without posting any bytes. The event
/// itself is queued (`use_send_queue`), so the timeline owns one local echo and
/// `retry` can unwedge that exact event with the same transaction id.
///
/// The room's `com.beeper.room_features` gates the media type and the caption:
/// when the type's `caption` is not supported (gmessages RCS advertises `-2`),
/// the upload goes without an MSC2530 caption and the caption follows as its
/// own `m.text` in the same send queue. The caption is an
/// [`Outgoing`](crate::backend::Outgoing), so a mention in it keeps its pill on
/// either shape.
pub async fn send_attachment(timeline: &Timeline, upload: &Upload<'_>) -> Result<(), SendError> {
    let caption = upload
        .caption
        .filter(|caption| !caption.body.trim().is_empty());
    if let Some(caption) = caption {
        check_body(&caption.body)?;
    }
    // `com.beeper.room_features` decides both whether the media type is
    // accepted and whether the caption may ride on it. bridgev2 rejects an
    // `m.image` whose `filename` is set and `body != filename` when the type's
    // `caption` level is -2 (`ErrCaptionsNotAllowed`), and drops it silently at
    // -1. gmessages advertises exactly that for RCS, so a captioned picture
    // there must become a picture plus a text message (booplet-doi).
    let caps = capabilities(timeline).await;
    let support = caps.files.for_mime(upload.mime);
    if !support.send {
        return Err(SendError::new(
            "this chat does not accept that kind of attachment",
        ));
    }
    let split_caption = caption.is_some() && !support.caption;
    if split_caption && !caps.text {
        return Err(SendError::new("this chat cannot carry a caption"));
    }
    let bytes = upload.data()?;
    let limit = timeline
        .room()
        .client()
        .load_or_fetch_max_upload_size()
        .await
        .map_err(|e| SendError::new(format!("media config: {e}")))?;
    let request_size = matrix_sdk::ruma::UInt::new_wrapping(bytes.len() as u64);
    if request_size > limit {
        return Err(SendError::new(
            "the file is larger than the server's upload limit",
        ));
    }
    let mime = upload
        .mime
        .parse()
        .map_err(|_| SendError::new("the attachment has an invalid MIME type"))?;
    let mut config = AttachmentConfig::default();
    if let Some(caption) = caption.filter(|_| !split_caption) {
        // The caption is a message body like any other: a mention pill rides it
        // as `formatted_body` plus `m.mentions`, gated on `formatting.user_link`
        // exactly as a text send is.
        let (text, mentions) = outgoing_text(caption, &caps);
        config.caption = Some(text);
        config.mentions = mentions;
    }
    if let Some(in_reply_to) = upload.in_reply_to {
        let event_id = OwnedEventId::try_from(in_reply_to)
            .map_err(|_| SendError::new("the reply target is not an event id"))?;
        config.in_reply_to = Some(event_id);
    }
    config.txn_id = Some(upload.txn.into());
    let source = AttachmentSource::Data {
        bytes,
        filename: upload.name.to_owned(),
    };
    timeline
        .send_attachment(source, mime, config)
        .use_send_queue()
        .await
        .map_err(|e| SendError::new(format!("attachment: {e}")))?;
    if let Some(caption) = caption.filter(|_| split_caption) {
        // The caption is a second event in the same room send queue, so it is
        // ordered behind the upload (the queue sends requests in order, even
        // while the image is wedged). It gets its own event and its own
        // transaction id; only the image carries the reply relation. Everything
        // that can fail on content (length, MIME, target) was checked before
        // the image was queued. Sending it through `send_outgoing` keeps its
        // mention pills (and the same user-link gate) on this path too.
        send_outgoing(timeline, caption).await?;
    }
    Ok(())
}

/// The text/reply request surface of the live account. There is deliberately no
/// edit, raw redaction, receipt, typing or account-data variant, so those remain
/// unrepresentable in this module. The reaction toggle returns no send handle
/// and lives in [`react`].
#[derive(Clone, Copy, Debug)]
pub enum Request<'a> {
    Text(&'a str),
    Reply { body: &'a str, event_id: &'a str },
}

impl Request<'_> {
    /// Queue this request on `timeline` (the open room's live timeline).
    pub async fn send(&self, timeline: &Timeline) -> Result<SendHandle, SendError> {
        match *self {
            Request::Text(body) => send_text(timeline, body).await,
            Request::Reply { body, event_id } => send_reply(timeline, body, event_id).await,
        }
    }
}

/// Add or remove this account's own reaction `key` on `item_id`.
///
/// `Timeline::toggle_reaction` performs the only lookup this module needs: it
/// asks the timeline whether the own user already has `key` on the target, and
/// either sends one `m.reaction` annotation or redacts exactly the aggregated
/// reaction event id. There is no event id parameter here other than the
/// target, so no code path can redact a message or another sender's reaction.
///
/// `item_id` is the row id as the UI carries it: a remote event id, or a
/// not-yet-sent local echo's transaction id (the timeline resolves both).
/// Returns `true` when a reaction was added, `false` when one was removed.
pub async fn react(timeline: &Timeline, item_id: &str, key: &str) -> Result<bool, SendError> {
    if !capabilities(timeline).await.react {
        return Err(SendError::new("this chat does not accept reactions"));
    }
    check_reaction_key(key)?;
    let target = reaction_target(item_id)?;
    timeline
        .toggle_reaction(&target, key)
        .await
        .map_err(|e| SendError::new(format!("reaction: {e}")))
}

/// The timeline item a reaction targets. A remote row is its event id; a local
/// echo has no event id yet and is addressed by transaction id.
fn reaction_target(item_id: &str) -> Result<TimelineEventItemId, SendError> {
    if item_id.starts_with('$') {
        OwnedEventId::try_from(item_id)
            .map(TimelineEventItemId::EventId)
            .map_err(|_| SendError::new("the reaction target is not an event id"))
    } else if item_id.is_empty() {
        Err(SendError::new("the reaction target is unknown"))
    } else {
        Ok(TimelineEventItemId::TransactionId(item_id.into()))
    }
}

fn check_reaction_key(key: &str) -> Result<(), SendError> {
    if key.trim().is_empty() {
        return Err(SendError::new("refusing to send an empty reaction"));
    }
    // Matrix caps a reaction key at 64 bytes; refusing here means the queue
    // never holds an event the homeserver would reject.
    if key.len() > 64 {
        return Err(SendError::new("the reaction key is over 64 bytes"));
    }
    Ok(())
}

// -- edits and redactions of your own messages ------------------------------

/// Replace the text of this account's own message `event_id`.
///
/// The item must be in the open timeline, be the signed-in user's, and be an
/// editable message; anything else is refused locally with no request. The new
/// body travels as an [`Outgoing`](crate::backend::Outgoing), so a mention in
/// the edited text keeps its `formatted_body`/`m.mentions` pair inside
/// `m.new_content` (the event a bridge applies) under the same
/// `formatting.user_link` gate as a new send.
pub async fn edit_message(
    timeline: &Timeline,
    event_id: &str,
    outgoing: &crate::backend::Outgoing,
) -> Result<(), SendError> {
    check_body(&outgoing.body)?;
    let caps = capabilities(timeline).await;
    if !caps.edit {
        return Err(SendError::new("this chat does not accept edits"));
    }
    let event_id = OwnedEventId::try_from(event_id)
        .map_err(|_| SendError::new("the edit target is not an event id"))?;
    check_own(timeline, &event_id, true).await?;
    let (text, mentions) = outgoing_text(outgoing, &caps);
    let mut content = RoomMessageEventContentWithoutRelation::new(MessageType::Text(text));
    content.mentions = mentions;
    timeline
        .edit(
            &TimelineEventItemId::EventId(event_id),
            EditedContent::RoomMessage(content),
        )
        .await
        .map_err(|e| SendError::new(format!("edit: {e}")))
}

/// Redact this account's own message `event_id`.
///
/// The same ownership lookup guards the call: a row sent by somebody else is
/// refused before the send queue sees it.
pub async fn redact_message(timeline: &Timeline, event_id: &str) -> Result<(), SendError> {
    if !capabilities(timeline).await.delete {
        return Err(SendError::new("this chat does not accept deletions"));
    }
    let event_id = OwnedEventId::try_from(event_id)
        .map_err(|_| SendError::new("the redaction target is not an event id"))?;
    check_own(timeline, &event_id, false).await?;
    timeline
        .redact(&TimelineEventItemId::EventId(event_id), None)
        .await
        .map_err(|e| SendError::new(format!("redact: {e}")))
}

/// The shared ownership gate for [`edit_message`] and [`redact_message`].
async fn check_own(
    timeline: &Timeline,
    event_id: &OwnedEventId,
    require_editable: bool,
) -> Result<(), SendError> {
    let items = timeline.items().await;
    let Some(item) = items.iter().find_map(|item| {
        let event = item.as_event()?;
        (event.event_id() == Some(event_id)).then_some(event)
    }) else {
        return Err(SendError::new("the message is not in the open timeline"));
    };
    if !item.is_own() {
        return Err(SendError::new("only your own messages can be changed"));
    }
    if require_editable && !item.is_editable() {
        return Err(SendError::new("this message cannot be edited"));
    }
    Ok(())
}

// -- receipts and typing ----------------------------------------------------

/// Mark the room read through `event_id`: the read receipt, the `m.fully_read`
/// marker and the cleared Beeper mark-unread flag.
///
/// `private_receipt` swaps `m.read` for `m.read.private`, Matrix's receipt that
/// syncs to this account's own devices but is never forwarded to other people
/// (the "don't send read receipts" preference). `m.fully_read` is account data
/// and is written either way, so this client's position stays in step.
pub async fn mark_read(
    room: &Room,
    event_id: &str,
    private_receipt: bool,
) -> Result<(), SendError> {
    let event_id = OwnedEventId::try_from(event_id)
        .map_err(|_| SendError::new("the read marker is not an event id"))?;
    let mut receipts = Receipts::new().fully_read_marker(Some(event_id.clone()));
    receipts = if private_receipt {
        receipts.private_read_receipt(Some(event_id))
    } else {
        receipts.public_read_receipt(Some(event_id))
    };
    room.send_multiple_receipts(receipts)
        .await
        .map_err(|e| SendError::new(format!("receipt: {e}")))?;
    // Beeper's mark-unread lives in room account data, which the receipt path
    // does not touch. Clearing it is part of having read the chat.
    room.set_unread_flag(false)
        .await
        .map_err(|e| SendError::new(format!("clear marked unread: {e}")))
}

/// Tell the room whether this account is typing.
pub async fn set_typing(room: &Room, typing: bool) -> Result<(), SendError> {
    room.typing_notice(typing)
        .await
        .map_err(|e| SendError::new(format!("typing: {e}")))
}

// -- Beeper inbox writes ----------------------------------------------------

/// Archive or unarchive the room (`com.beeper.inbox.done`).
///
/// The timestamp is Beeper's archive order input; unarchiving writes the empty
/// content, which every Beeper client reads as "in the inbox".
pub async fn set_archived(room: &Room, archived: bool) -> Result<(), SendError> {
    let content = if archived {
        json!({ "updated_ts": now_ms(), "at_order": 0 })
    } else {
        json!({})
    };
    set_room_account_data(room, booplet_core::inbox::INBOX_DONE_EVENT, &content).await
}

/// Pin or unpin the room (`m.favourite`).
pub async fn set_pinned(room: &Room, pinned: bool) -> Result<(), SendError> {
    set_tag(room, TagName::Favorite, pinned).await
}

/// Set a pinned room's `m.favourite` tag `order` (0..1).
///
/// The favourites strip's drag writes the midpoint between the moved row's new
/// neighbours (or a renormalised value) here. Beeper Desktop and mobile read the
/// same field; `matrix-sdk`'s `set_tag` is one tag write and leaves every other
/// tag (low priority, custom labels) untouched.
pub async fn set_favourite_order(room: &Room, order: f64) -> Result<(), SendError> {
    if !order.is_finite() || !(0.0..=1.0).contains(&order) {
        return Err(SendError::new("the favourite order is not between 0 and 1"));
    }
    let mut info = TagInfo::new();
    info.order = Some(order);
    room.set_tag(TagName::Favorite, info)
        .await
        .map(|_| ())
        .map_err(|e| SendError::new(format!("tag order: {e}")))
}

/// Move the room into or out of the low-priority archive (`m.lowpriority`).
pub async fn set_low_priority(room: &Room, low_priority: bool) -> Result<(), SendError> {
    set_tag(room, TagName::LowPriority, low_priority).await
}

/// Mute or unmute the room (`com.beeper.mute` plus the room push rule).
///
/// `muted_until: -1` is Beeper's "forever"; the empty content clears the mute.
/// Mute has two halves because Beeper clients and homeserver push look at
/// different state: the account data drives the Beeper UI, and a room-scoped
/// push rule (`global`/`room`/`{roomId}`, no actions) is what stops the
/// homeserver pushing for clients that ignore `com.beeper.mute`
/// (`docs/research/02-beeper-protocol.md` §3.4). Beeper's own client writes both
/// together and deletes the rule on unmute, treating a missing rule as already
/// unmuted.
pub async fn set_muted(room: &Room, muted: bool) -> Result<(), SendError> {
    let content = if muted {
        json!({ "muted_until": booplet_core::inbox::MUTED_FOREVER })
    } else {
        json!({})
    };
    set_room_account_data(room, booplet_core::inbox::MUTE_EVENT, &content).await?;
    set_room_mute_rule(room, muted).await
}

/// The push-rule half of mute: `PUT /pushrules/global/room/{roomId}` with no
/// actions, then enable the rule; `DELETE` the same rule on unmute.
///
/// The empty action list is "match this room, do nothing" (no `notify`), which
/// is how a room rule silences one room without touching any other rule. A rule
/// that is re-created over a disabled one stays disabled, so the enable call is
/// part of the write, exactly as Beeper's client does it. Deleting a rule that
/// is not there (`M_NOT_FOUND`) is success: the room is already unmuted.
async fn set_room_mute_rule(room: &Room, muted: bool) -> Result<(), SendError> {
    let client = room.client();
    let room_id = room.room_id();
    if muted {
        let rule = NewPushRule::Room(NewSimplePushRule::new(room_id.to_owned(), Vec::new()));
        client
            .send(set_pushrule::v3::Request::new(rule))
            .await
            .map_err(|e| SendError::new(format!("mute rule: {e}")))?;
        let enable =
            set_pushrule_enabled::v3::Request::new(RuleKind::Room, room_id.to_string(), true);
        client
            .send(enable)
            .await
            .map_err(|e| SendError::new(format!("mute rule enable: {e}")))?;
        return Ok(());
    }
    let request = delete_pushrule::v3::Request::new(RuleKind::Room, room_id.to_string());
    match client.send(request).await {
        Ok(_) => Ok(()),
        Err(e) if e.client_api_error_kind() == Some(&ErrorKind::NotFound) => Ok(()),
        Err(e) => Err(SendError::new(format!("unmute rule: {e}"))),
    }
}

/// Set or clear Beeper's `m.marked_unread` flag.
pub async fn set_marked_unread(room: &Room, unread: bool) -> Result<(), SendError> {
    let content = json!({ "unread": unread, "ts": now_ms() });
    set_room_account_data(room, booplet_core::inbox::MARKED_UNREAD_EVENT, &content).await
}

/// Leave the room (the server starts the leave; the next sync removes it).
pub async fn leave_room(room: &Room) -> Result<(), SendError> {
    room.leave()
        .await
        .map_err(|e| SendError::new(format!("leave: {e}")))
}

/// Start (or find) a DM with one bridge contact and return its room id.
///
/// This is the only **create** write in the client: `POST
/// /_matrix/provision/v3/create_dm/{identifier}` on the bridge owning the
/// contact (booplet-k6o). bridgev2 answers 200 with the existing portal or 201
/// when it created one; either way `dm_room_mxid` is the room to open, so the
/// caller never has to guess. The URL and the login selection come from the
/// same [`booplet_core::contacts::ProvisioningTarget`] the read path uses.
///
/// The identifier is the contact's network id (see the read API); it is
/// percent-encoded as one path segment. The session token is the bearer, which
/// the bridge accepts when it runs with `provisioning.allow_matrix_auth`.
pub async fn create_dm(
    target: &booplet_core::contacts::ProvisioningTarget,
    token: &str,
    identifier: &str,
) -> Result<String, SendError> {
    let identifier = identifier.trim();
    if identifier.is_empty() {
        return Err(SendError::new("no contact to start a chat with"));
    }
    let mut headers = reqwest::header::HeaderMap::new();
    let mut bearer = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|_| SendError::new("invalid access token"))?;
    bearer.set_sensitive(true);
    headers.insert(reqwest::header::AUTHORIZATION, bearer);
    let http = reqwest::Client::builder()
        .default_headers(headers)
        .timeout(booplet_core::contacts::TIMEOUT)
        .build()
        .map_err(|e| SendError::new(format!("http client: {e}")))?;
    let path = format!(
        "v3/create_dm/{}",
        booplet_core::contacts::percent_encode_path(identifier)
    );
    let res = target
        .request(&http, reqwest::Method::POST, &path)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| SendError::new(format!("create dm: {e}")))?;
    let status = res.status();
    let body = res.text().await.unwrap_or_default();
    if !status.is_success() {
        let value: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
        let message = value
            .get("error")
            .and_then(|v| v.as_str())
            .filter(|m| !m.is_empty())
            .unwrap_or("the bridge refused to start the chat");
        return Err(SendError::new(message));
    }
    let value: serde_json::Value = serde_json::from_str(&body)
        .map_err(|e| SendError::new(format!("create dm response: {e}")))?;
    let room_id = value
        .get("dm_room_mxid")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| SendError::new("the bridge created no room"))?;
    Ok(room_id.to_owned())
}

async fn set_tag(room: &Room, tag: TagName, on: bool) -> Result<(), SendError> {
    if on {
        room.set_tag(tag, TagInfo::new())
            .await
            .map_err(|e| SendError::new(format!("tag: {e}")))?;
    } else {
        room.remove_tag(tag)
            .await
            .map_err(|e| SendError::new(format!("untag: {e}")))?;
    }
    Ok(())
}

/// Write one room account data event by its raw event type.
async fn set_room_account_data(
    room: &Room,
    event_type: &str,
    value: &serde_json::Value,
) -> Result<(), SendError> {
    let content: Raw<AnyRoomAccountDataEventContent> =
        Raw::<AnyRoomAccountDataEventContent>::from_json_string(value.to_string())
            .map_err(|e| SendError::new(format!("account data content: {e}")))?;
    room.set_account_data_raw(RoomAccountDataEventType::from(event_type), content)
        .await
        .map_err(|e| SendError::new(format!("account data: {e}")))?;
    Ok(())
}

/// Milliseconds since the Unix epoch, for Beeper's timestamp fields.
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn check_body(body: &str) -> Result<(), SendError> {
    if body.trim().is_empty() {
        return Err(SendError::new("refusing to send an empty message"));
    }
    if body.chars().count() > MAX_BODY_CHARS {
        return Err(SendError::new(
            "the message is over the 65 536 character limit",
        ));
    }
    Ok(())
}

/// Resume the sends the SDK persisted from an earlier run.
///
/// matrix-sdk already persists every queued request (text, reply relation and
/// the bytes of a pending media upload) in the SQLite state store, including
/// whether it failed. Without this call the store's unsent requests only resume
/// when their room's send queue is opened for the first time — i.e. when the
/// user reopens that chat. Calling it once at session start re-spawns the queue
/// for every room with unsent work, so a message queued before a crash or power
/// loss is delivered on the next launch with its original transaction id (the
/// homeserver de-duplicates a send that actually arrived).
///
/// This lives in the gated write transport because it resumes account writes;
/// the read-only builds never compile it. It is a no-op when the queue is
/// disabled, and a no-op when nothing is pending.
pub async fn resume_pending_sends(client: &matrix_sdk::Client) {
    client
        .send_queue()
        .respawn_tasks_for_rooms_with_unsent_requests()
        .await;
}

/// Retry a failed local echo in place.
///
/// Any send error disables the room's queue, so re-enable it first; `unwedge`
/// then resends the exact same queued event — **same transaction id**, content
/// and reply relation — so the homeserver de-duplicates a retry that raced a
/// successful first attempt, and the local echo keeps its place.
pub async fn retry(timeline: &Timeline, handle: &SendHandle) -> Result<(), SendError> {
    timeline.room().send_queue().set_enabled(true);
    handle
        .unwedge()
        .await
        .map_err(|e| SendError::new(format!("retry: {e}")))
}

/// The retryable send handles behind local echoes, keyed by transaction id.
///
/// Generic over the handle so the bookkeeping is unit-testable without a
/// homeserver; production uses [`LiveOutbox`] with matrix-sdk's
/// [`SendHandle`].
///
/// Bounded: a failed send older than the window is no longer retryable from the
/// UI anyway, and a map that only grows is a leak in a long session.
pub struct Outbox<H> {
    handles: HashMap<String, H>,
    order: VecDeque<String>,
}

impl<H> Default for Outbox<H> {
    fn default() -> Self {
        Outbox {
            handles: HashMap::new(),
            order: VecDeque::new(),
        }
    }
}

impl<H> Outbox<H> {
    /// How many failed sends can be retried at once.
    pub const MAX_ATTEMPTS: usize = 64;

    /// Remember the handle behind local echo `txn`.
    ///
    /// Returns `false` when the transaction id is already known: one echo has
    /// exactly one retry slot, so a replayed echo cannot overwrite the handle a
    /// visible failure points at (the first handle is the queued event).
    pub fn insert(&mut self, txn: &str, handle: H) -> bool {
        if self.handles.contains_key(txn) {
            return false;
        }
        while self.handles.len() >= Self::MAX_ATTEMPTS {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.handles.remove(&oldest);
        }
        self.order.push_back(txn.to_owned());
        self.handles.insert(txn.to_owned(), handle);
        true
    }

    /// Take the handle behind a failed echo so it can be retried. An attempt is
    /// taken once: two presses cannot retry the same queue item twice.
    pub fn take(&mut self, txn: &str) -> Option<H> {
        let handle = self.handles.remove(txn)?;
        self.order.retain(|id| id != txn);
        Some(handle)
    }

    pub fn len(&self) -> usize {
        self.handles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.handles.is_empty()
    }

    /// Forget everything (room switch or window close).
    pub fn clear(&mut self) {
        self.handles.clear();
        self.order.clear();
    }
}

/// The production registry: a `SendHandle` per local echo.
pub type LiveOutbox = Outbox<SendHandle>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_is_registered_once_and_taken_once() {
        let mut outbox: Outbox<u32> = Outbox::default();
        assert!(outbox.insert("t1", 7));
        assert!(
            !outbox.insert("t1", 8),
            "a repeated transaction id must not replace the first handle"
        );
        assert_eq!(outbox.len(), 1);
        assert_eq!(outbox.take("t1"), Some(7));
        assert_eq!(outbox.take("t1"), None, "an attempt is taken once");
        assert!(outbox.is_empty());
    }

    #[test]
    fn the_retry_window_is_bounded_and_drops_the_oldest() {
        let mut outbox: Outbox<u32> = Outbox::default();
        for i in 0..(Outbox::<u32>::MAX_ATTEMPTS + 5) {
            assert!(outbox.insert(&format!("t{i}"), i as u32));
        }
        assert_eq!(outbox.len(), Outbox::<u32>::MAX_ATTEMPTS);
        assert_eq!(outbox.take("t0"), None, "the oldest attempt fell out");
        let newest = Outbox::<u32>::MAX_ATTEMPTS + 4;
        assert!(outbox.take(&format!("t{newest}")).is_some());
        outbox.clear();
        assert_eq!(outbox.len(), 0);
    }

    #[test]
    fn an_empty_or_oversized_body_is_refused_before_the_queue() {
        assert!(check_body("  \n ").is_err());
        assert!(check_body(&"x".repeat(MAX_BODY_CHARS + 1)).is_err());
        assert!(check_body("hello").is_ok());
        // The cap is characters, not bytes: a multi-byte body at the limit is fine.
        let wide = "é".repeat(MAX_BODY_CHARS);
        assert!(check_body(&wide).is_ok());
    }

    #[test]
    fn a_reaction_key_and_target_are_validated_before_the_queue() {
        assert!(check_reaction_key("").is_err());
        assert!(check_reaction_key("   ").is_err());
        assert!(check_reaction_key("👍").is_ok());
        assert!(check_reaction_key(&"x".repeat(65)).is_err());

        // Remote rows are event ids; local echoes are transaction ids.
        assert!(matches!(
            reaction_target("$event"),
            Ok(TimelineEventItemId::EventId(_))
        ));
        assert!(matches!(
            reaction_target("txn-1"),
            Ok(TimelineEventItemId::TransactionId(_))
        ));
        assert!(reaction_target("").is_err());
    }
}
