//! Outgoing text messages and replies through the open matrix-sdk-ui
//! `Timeline` (compiled only with the `live-send` feature).
//!
//! * `submit` is the only code in the workspace that calls
//!   `Timeline::send` / `Timeline::send_reply`. Replies use matrix-sdk's reply
//!   builder, so the `m.in_reply_to` relation and the spec-required rich-reply
//!   fallback (`> <@user> …`) are produced by the SDK.
//! * The timeline owns the local echo: it is appended as a pending item, moves
//!   to `Sent` when the homeserver returns an event id, and to `SendingFailed`
//!   on a permanent error. [`Outgoing`] remembers the `SendHandle` behind each
//!   local echo so a failed send can be retried in place (`unwedge`), which
//!   keeps the same echo and its reply relation.
//! * Nothing here sends receipts, read markers or typing notifications. The
//!   read-only guard (`scripts/check-readonly.sh`) enforces that those APIs do
//!   not appear in this file, and `live/timeline.rs` only *tracks* receipts.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use matrix_sdk::ruma::OwnedEventId;
use matrix_sdk::ruma::events::room::message::{
    MessageType, RoomMessageEventContent, RoomMessageEventContentWithoutRelation,
    TextMessageEventContent,
};
use matrix_sdk::send_queue::SendHandle;
use matrix_sdk_ui::timeline::{Error as TimelineError, Timeline};

/// The matrix-sdk-ui timeline currently feeding the chat pane.
#[derive(Clone)]
pub struct ActiveTimeline {
    pub room_id: String,
    pub timeline: Arc<Timeline>,
}

/// Association between timeline local echoes (transaction ids) and the handle
/// that can abort/resend them.
///
/// `Timeline::send` does not expose the transaction id of the queued event, and
/// the local echo arrives through a different task than the one that received
/// the handle. Both sides meet here, matched by body in FIFO order:
///
/// * `handle_ready` — the send future resolved before the echo was mapped;
/// * `echo_seen` — the mapper saw the local echo first.
///
/// Generic over the handle so the bookkeeping is unit-testable without a
/// homeserver; in production `H = SendHandle`.
pub struct Pairing<H> {
    /// Handles waiting for their transaction id.
    awaiting_echo: VecDeque<Pending<H>>,
    /// Transaction ids waiting for their handle.
    awaiting_handle: VecDeque<(String, String)>,
    /// txn id → the attempt that produced it (for retry).
    attempts: HashMap<String, Attempt<H>>,
}

struct Pending<H> {
    body: String,
    handle: H,
    reply_to: Option<OwnedEventId>,
}

struct Attempt<H> {
    handle: H,
    body: String,
    reply_to: Option<OwnedEventId>,
}

/// The production registry.
pub type Outgoing = Pairing<SendHandle>;

impl<H> Default for Pairing<H> {
    fn default() -> Self {
        Self {
            awaiting_echo: VecDeque::new(),
            awaiting_handle: VecDeque::new(),
            attempts: HashMap::new(),
        }
    }
}

impl<H> Pairing<H> {
    const MAX_ATTEMPTS: usize = 64;
    const MAX_WAITING: usize = 64;

    /// A send returned a handle. Pair it with an already-seen echo, or wait.
    pub fn handle_ready(&mut self, body: String, handle: H, reply_to: Option<OwnedEventId>) {
        if let Some(index) = self
            .awaiting_handle
            .iter()
            .position(|(seen_body, _)| *seen_body == body)
        {
            let (_, txn) = self.awaiting_handle.remove(index).expect("index checked");
            self.remember(txn, handle, body, reply_to);
        } else {
            self.awaiting_echo.push_back(Pending {
                body,
                handle,
                reply_to,
            });
            if self.awaiting_echo.len() > Self::MAX_WAITING {
                self.awaiting_echo.pop_front();
            }
        }
    }

    /// A local echo was mapped. `body` must be the event's plain-text body.
    pub fn echo_seen(&mut self, txn: &str, body: &str) {
        if let Some(index) = self
            .awaiting_echo
            .iter()
            .position(|pending| pending.body == body)
        {
            let pending = self.awaiting_echo.remove(index).expect("index checked");
            self.remember(
                txn.to_owned(),
                pending.handle,
                pending.body,
                pending.reply_to,
            );
        } else {
            self.awaiting_handle
                .push_back((body.to_owned(), txn.to_owned()));
            if self.awaiting_handle.len() > Self::MAX_WAITING {
                self.awaiting_handle.pop_front();
            }
        }
    }

    /// Take the attempt behind a failed local echo, so it can be retried.
    pub fn take(&mut self, txn: &str) -> Option<(H, String, Option<OwnedEventId>)> {
        self.attempts
            .remove(txn)
            .map(|attempt| (attempt.handle, attempt.body, attempt.reply_to))
    }

    /// Forget everything (room switch / window close).
    pub fn clear(&mut self) {
        self.awaiting_echo.clear();
        self.awaiting_handle.clear();
        self.attempts.clear();
    }

    fn remember(&mut self, txn: String, handle: H, body: String, reply_to: Option<OwnedEventId>) {
        if self.attempts.len() >= Self::MAX_ATTEMPTS {
            // Bounded: failed local echoes older than this are no longer
            // retryable from the UI anyway.
            self.attempts.clear();
        }
        self.attempts.insert(
            txn,
            Attempt {
                handle,
                body,
                reply_to,
            },
        );
    }
}

/// Send `body` as an `m.room.message`/`m.text`, optionally as a reply to
/// `reply_to`. Returns the matrix-sdk send handle (the local echo is already in
/// the timeline).
pub async fn submit(
    timeline: &Timeline,
    body: &str,
    reply_to: Option<OwnedEventId>,
) -> Result<SendHandle, TimelineError> {
    let content = RoomMessageEventContentWithoutRelation::new(MessageType::Text(
        TextMessageEventContent::plain(body.to_owned()),
    ));
    match reply_to {
        Some(event_id) => timeline.send_reply(content, event_id).await,
        None => {
            timeline
                .send(RoomMessageEventContent::from(content).into())
                .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;
    use matrix_sdk::ruma::{event_id, room_id, user_id};
    use matrix_sdk::test_utils::mocks::MatrixMockServer;
    use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
    use matrix_sdk_ui::timeline::RoomExt;
    use serde_json::{Value, json};
    use std::time::Duration;

    async fn setup() -> (MatrixMockServer, matrix_sdk::Client, matrix_sdk::Room) {
        let server = MatrixMockServer::new().await;
        let client = server.client_builder().build().await;
        // The send queue refuses to send until it knows the room's encryption
        // state; a 404 makes it park the event.
        server.mock_room_state_encryption().plain().mount().await;
        let room_id = room_id!("!live-send:example.org");
        let factory = EventFactory::new()
            .room(room_id)
            .sender(user_id!("@alice:example.org"));
        let room = server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(room_id).add_timeline_event(
                    factory
                        .text_msg("the original")
                        .event_id(event_id!("$original"))
                        .into_raw_sync(),
                ),
            )
            .await;
        (server, client, room)
    }

    fn send_requests(requests: &[wiremock::Request]) -> Vec<&wiremock::Request> {
        requests
            .iter()
            .filter(|request| request.url.path().contains("/send/m.room.message"))
            .collect()
    }

    fn body_of(request: &wiremock::Request) -> Value {
        serde_json::from_slice(&request.body).expect("JSON send body")
    }

    /// The send queue posts asynchronously; wait for the expected number of
    /// `PUT /rooms/…/send/m.room.message/…` requests.
    async fn wait_for_sends(server: &MatrixMockServer, expected: usize) {
        for _ in 0..200 {
            let requests = server.received_requests().await.expect("recorded requests");
            if send_requests(&requests).len() >= expected {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let requests = server.received_requests().await.expect("recorded requests");
        let paths: Vec<String> = requests
            .iter()
            .map(|r| format!("{} {}", r.method, r.url.path()))
            .collect();
        panic!(
            "expected {expected} send requests, saw {}; paths={paths:?}",
            send_requests(&requests).len()
        );
    }

    /// Wait for the first local echo and return its transaction id.
    async fn first_local_echo(
        stream: &mut (
                 impl futures_util::Stream<
            Item = Vec<
                matrix_sdk_ui::eyeball_im::VectorDiff<Arc<matrix_sdk_ui::timeline::TimelineItem>>,
            >,
        > + Unpin
             ),
    ) -> String {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let diffs = stream.next().await.expect("timeline stream");
                for diff in diffs {
                    if let matrix_sdk_ui::eyeball_im::VectorDiff::PushBack { value } = diff
                        && let Some(event) = value.as_event()
                        && event.is_local_echo()
                    {
                        return event
                            .transaction_id()
                            .map(ToString::to_string)
                            .unwrap_or_default();
                    }
                }
            }
        })
        .await
        .expect("local echo timeout")
    }

    fn no_receipts_or_typing(requests: &[wiremock::Request]) {
        for request in requests {
            let path = request.url.path();
            assert!(
                !path.contains("/receipt/") && !path.contains("/read_markers"),
                "sending must not post read receipts: {path}"
            );
            assert!(
                !path.contains("/typing"),
                "sending must not post typing notifications: {path}"
            );
        }
    }

    #[tokio::test]
    async fn plain_text_send_uses_the_timeline_echo_and_no_receipts_or_typing() {
        let (server, _client, room) = setup().await;
        let timeline = room
            .timeline_builder()
            .build()
            .await
            .expect("build timeline");
        let (_items, mut stream) = timeline.subscribe().await;

        server
            .mock_room_send()
            .ok(event_id!("$sent"))
            .expect(1)
            .mount()
            .await;

        let handle = submit(&timeline, "hello live", None)
            .await
            .expect("send plain text");
        let txn = first_local_echo(&mut stream).await;
        assert!(!txn.is_empty(), "local echo has a transaction id");

        // The retry registry pairs the handle with the echo even when the echo
        // is observed first (the normal order inside the timeline task).
        let mut outgoing = Outgoing::default();
        outgoing.echo_seen(&txn, "hello live");
        outgoing.handle_ready("hello live".into(), handle, None);
        let (_, body, reply_to) = outgoing.take(&txn).expect("retryable attempt");
        assert_eq!(body, "hello live");
        assert!(reply_to.is_none());

        wait_for_sends(&server, 1).await;
        let requests = server.received_requests().await.expect("recorded requests");
        let sends = send_requests(&requests);
        assert_eq!(sends.len(), 1);
        assert_eq!(body_of(sends[0])["msgtype"], json!("m.text"));
        assert_eq!(body_of(sends[0])["body"], json!("hello live"));
        assert!(
            body_of(sends[0]).get("m.relates_to").is_none(),
            "a plain message carries no relation"
        );
        no_receipts_or_typing(&requests);
    }

    #[tokio::test]
    async fn reply_carries_the_spec_relation_and_fallback() {
        let (server, _client, room) = setup().await;
        let timeline = room
            .timeline_builder()
            .build()
            .await
            .expect("build timeline");
        let _stream = timeline.subscribe().await;

        server
            .mock_room_send()
            .ok(event_id!("$reply"))
            .expect(1)
            .mount()
            .await;
        // `send_reply` asks the room for the replied-to event; serve it from the
        // mock homeserver even though the timeline was subscribed late.
        let original = EventFactory::new()
            .room(room_id!("!live-send:example.org"))
            .sender(user_id!("@alice:example.org"))
            .text_msg("the original")
            .event_id(event_id!("$original"))
            .into_event();
        server
            .mock_room_event()
            .match_event_id()
            .ok(original)
            .mount()
            .await;

        submit(
            &timeline,
            "hi there",
            Some(event_id!("$original").to_owned()),
        )
        .await
        .expect("send reply");

        wait_for_sends(&server, 1).await;
        let requests = server.received_requests().await.expect("recorded requests");
        let sends = send_requests(&requests);
        assert_eq!(sends.len(), 1);
        let body = body_of(sends[0]);
        assert_eq!(body["msgtype"], json!("m.text"), "body={body}");
        // Matrix replies use the canonical `m.relates_to.m.in_reply_to` shape
        // (they are not relations with a `rel_type`).
        assert_eq!(
            body["m.relates_to"]["m.in_reply_to"]["event_id"],
            json!("$original"),
            "body={body}"
        );
        assert_eq!(body["body"], json!("hi there"));
        no_receipts_or_typing(&requests);
    }

    #[tokio::test]
    async fn permanent_failure_is_retried_in_place() {
        let (server, _client, room) = setup().await;
        let timeline = room
            .timeline_builder()
            .build()
            .await
            .expect("build timeline");
        let (_items, mut stream) = timeline.subscribe().await;

        // A permanent 413 parks the event and marks the local echo failed.
        server
            .mock_room_send()
            .error_too_large()
            .up_to_n_times(1)
            .mount()
            .await;
        server
            .mock_room_send()
            .ok(event_id!("$retried"))
            .expect(1)
            .mount()
            .await;

        let handle = submit(&timeline, "please retry", None)
            .await
            .expect("queued");
        let txn = first_local_echo(&mut stream).await;
        assert!(!txn.is_empty());

        // Wait until the queue reports the failure on that same local echo.
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let diffs = stream.next().await.expect("timeline stream");
                for diff in diffs {
                    if let matrix_sdk_ui::eyeball_im::VectorDiff::Set { value, .. } = diff
                        && let Some(event) = value.as_event()
                        && event.transaction_id().is_some_and(|id| id.as_str() == txn)
                        && matches!(
                            event.send_state(),
                            Some(matrix_sdk_ui::timeline::EventSendState::SendingFailed { .. })
                        )
                    {
                        return;
                    }
                }
            }
        })
        .await
        .expect("failed echo timeout");

        // The production retry path: any send error disables the room queue, so
        // re-enable it, then `unwedge` retries the parked request in place
        // (same local echo, content and reply link).
        timeline.room().send_queue().set_enabled(true);
        handle.unwedge().await.expect("retry the parked request");

        wait_for_sends(&server, 2).await;
        let requests = server.received_requests().await.expect("recorded requests");
        let sends = send_requests(&requests);
        assert_eq!(sends.len(), 2, "one failed + one retried send");
        assert_eq!(body_of(sends[1])["body"], json!("please retry"));
        no_receipts_or_typing(&requests);
    }

    #[test]
    fn pairing_is_fifo_and_order_independent() {
        // echo before handle
        let mut first: Pairing<u32> = Pairing::default();
        first.echo_seen("$txn-a", "body a");
        first.handle_ready("body a".into(), 1, Some(event_id!("$original").to_owned()));
        assert_eq!(
            first.take("$txn-a").map(|(h, b, r)| (h, b, r.is_some())),
            Some((1, "body a".to_owned(), true))
        );
        assert!(first.take("$txn-a").is_none(), "an attempt is taken once");

        // handle before echo, and a different body in between must not steal it
        let mut second: Pairing<u32> = Pairing::default();
        second.handle_ready("other".into(), 9, None);
        second.handle_ready("body b".into(), 2, None);
        second.echo_seen("$txn-other", "other");
        second.echo_seen("$txn-b", "body b");
        assert_eq!(second.take("$txn-other").map(|a| a.0), Some(9));
        assert_eq!(second.take("$txn-b").map(|a| a.0), Some(2));
        second.clear();
        assert!(second.take("$txn-b").is_none());
    }
}
