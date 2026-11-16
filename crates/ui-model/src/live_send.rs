//! Outgoing text messages and replies on the live account (feature
//! `live-send`, off by default).
//!
//! This is the Rune port's equivalent of `crates/app/src/live/send.rs`, and the
//! only module in `ui-model`/`ui-rune` that may call a Matrix outgoing API.
//! `scripts/check-readonly.sh` enforces both halves: the forbidden APIs cannot
//! appear anywhere else, and this file may not contain a receipt, read marker,
//! typing notification, edit, redaction, reaction, room or account-data write.
//!
//! The typed surface is deliberately small — [`send_text`], [`send_reply`],
//! [`retry`] and the [`Outbox`] that remembers the `SendHandle` behind a local
//! echo. There is no code path for anything else, so "the live account can only
//! send the text the user typed" is a property of the module, not a runtime
//! check.
//!
//! The echo itself is matrix-sdk-ui's: `send` appends a pending item to the
//! open timeline, moves it to `Sent` when the homeserver returns an event id
//! and to `SendingFailed` on a permanent error. `live.rs` already streams
//! those items to the UI as `BackendEvent::TimelineChanges`, so the timeline
//! shows `Sending → Sent → Failed` without a second copy of the message.
//!
//! Nothing here talks to a homeserver by itself; the tests use matrix-sdk's
//! in-process mock homeserver (`MatrixMockServer`, wiremock), never an account.

use std::collections::{HashMap, VecDeque};
use std::fmt;

use matrix_sdk::ruma::OwnedEventId;
use matrix_sdk::ruma::events::room::message::{
    MessageType, RoomMessageEventContent, RoomMessageEventContentWithoutRelation,
    TextMessageEventContent,
};
use matrix_sdk::send_queue::SendHandle;
use matrix_sdk_ui::timeline::Timeline;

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

/// Send `body` as an `m.room.message`/`m.text`.
///
/// Returns matrix-sdk's send handle. The timeline's local echo for this message
/// exposes the same handle (`EventTimelineItem::local_echo_send_handle`), which
/// is how [`Outbox`] learns the transaction id behind a failed bubble.
pub async fn send_text(timeline: &Timeline, body: &str) -> Result<SendHandle, SendError> {
    check_body(body)?;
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

/// The complete set of things the live account may send: text, or text as a
/// reply. There is deliberately no edit, redaction, reaction, receipt, typing
/// or account-data variant, so those remain unrepresentable in this module.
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

fn check_body(body: &str) -> Result<(), SendError> {
    if body.trim().is_empty() {
        return Err(SendError::new("refusing to send an empty message"));
    }
    if body.chars().count() > MAX_BODY_CHARS {
        return Err(SendError::new("the message is over the 65 536 character limit"));
    }
    Ok(())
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
}
