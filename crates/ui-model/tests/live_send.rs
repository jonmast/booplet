//! P12: the live-send transport against matrix-sdk's **in-process** mock
//! homeserver (wiremock). Nothing here opens a session, reads the stored
//! account or reaches the network: `MatrixMockServer` listens on loopback only.
//!
//! The tests prove the four properties the package is accepted on:
//! * a plain send queues exactly one `m.room.message`/`m.text` with no relation,
//!   and its local echo's transaction id is the id in the HTTP path;
//! * a reply carries the spec's `m.relates_to.m.in_reply_to` relation;
//! * a permanent failure can be retried in place, and the retry reuses the
//!   **same transaction id** (so a retried send that raced a success cannot
//!   duplicate the event);
//! * no receipt or typing request is ever posted by the send path.

#![cfg(feature = "live-send")]
// matrix-sdk's builder/stream types are deeply nested; the same limit
// `ui-model`'s lib uses.
#![recursion_limit = "512"]

use std::time::Duration;

use beeper_lite_ui_model::live_send::{retry, send_reply, send_text};
use futures_util::StreamExt;
use matrix_sdk::ruma::{event_id, room_id, user_id};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use matrix_sdk_ui::eyeball_im::VectorDiff;
use matrix_sdk_ui::timeline::{RoomExt, TimelineItem};
use serde_json::{Value, json};

async fn setup() -> (MatrixMockServer, matrix_sdk::Room) {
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
    (server, room)
}

/// The `PUT /rooms/…/send/m.room.message/{txn}` requests the mock saw.
async fn send_requests(server: &MatrixMockServer) -> Vec<(String, Value)> {
    let requests = server.received_requests().await.expect("recorded requests");
    let mut out = Vec::new();
    for request in &requests {
        let path = request.url.path();
        if !path.contains("/send/m.room.message") {
            continue;
        }
        let txn = path.rsplit('/').next().unwrap_or_default().to_owned();
        let body = serde_json::from_slice(&request.body).expect("JSON send body");
        out.push((txn, body));
    }
    out
}

async fn wait_for_sends(server: &MatrixMockServer, expected: usize) {
    for _ in 0..200 {
        if send_requests(server).await.len() >= expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let seen = send_requests(server).await;
    assert_eq!(
        seen.len(),
        expected,
        "expected {expected} send requests, saw {}",
        seen.len()
    );
}

async fn assert_no_receipts_or_typing(server: &MatrixMockServer) {
    let requests = server.received_requests().await.expect("recorded requests");
    for request in &requests {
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

/// Wait for the first local echo and return `(transaction id, has send handle)`.
async fn first_local_echo<S>(stream: &mut S) -> (String, bool)
where
    S: futures_util::Stream<Item = Vec<VectorDiff<std::sync::Arc<TimelineItem>>>> + Unpin,
{
    let found = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let Some(diffs) = stream.next().await else {
                return None;
            };
            for diff in diffs {
                if let VectorDiff::PushBack { value } = diff
                    && let Some(event) = value.as_event()
                    && event.is_local_echo()
                {
                    let txn = event
                        .transaction_id()
                        .map(ToString::to_string)
                        .unwrap_or_default();
                    return Some((txn, event.local_echo_send_handle().is_some()));
                }
            }
        }
    })
    .await
    .expect("local echo timeout");
    found.expect("the timeline stream ended before the local echo")
}

#[tokio::test]
async fn plain_text_send_queues_one_event_and_its_echo_carries_the_txn_id() {
    let (server, room) = setup().await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    let (_items, mut stream) = timeline.subscribe().await;

    server
        .mock_room_send()
        .ok(event_id!("$sent"))
        .expect(1)
        .mount()
        .await;

    send_text(&timeline, "hello live").await.expect("queue");
    let (txn, has_handle) = first_local_echo(&mut stream).await;
    assert!(!txn.is_empty(), "the local echo has a transaction id");
    assert!(has_handle, "the echo exposes its send handle (the retry key)");

    wait_for_sends(&server, 1).await;
    let sends = send_requests(&server).await;
    assert_eq!(sends.len(), 1);
    let (sent_txn, body) = &sends[0];
    assert_eq!(
        sent_txn, &txn,
        "the HTTP transaction id is the id the UI's local echo shows"
    );
    assert_eq!(body["msgtype"], json!("m.text"));
    assert_eq!(body["body"], json!("hello live"));
    assert!(
        body.get("m.relates_to").is_none(),
        "a plain message carries no relation: {body}"
    );
    assert_no_receipts_or_typing(&server).await;
}

#[tokio::test]
async fn a_reply_carries_the_spec_in_reply_to_relation() {
    let (server, room) = setup().await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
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

    send_reply(&timeline, "hi there", "$original")
        .await
        .expect("queue the reply");

    wait_for_sends(&server, 1).await;
    let sends = send_requests(&server).await;
    assert_eq!(sends.len(), 1);
    let body = &sends[0].1;
    assert_eq!(body["msgtype"], json!("m.text"), "body={body}");
    // Matrix replies use the canonical `m.relates_to.m.in_reply_to` shape (they
    // are not relations with a `rel_type`).
    assert_eq!(
        body["m.relates_to"]["m.in_reply_to"]["event_id"],
        json!("$original"),
        "body={body}"
    );
    let text = body["body"].as_str().unwrap_or_default();
    assert!(
        text.contains("hi there"),
        "the reply body carries the typed text: {body}"
    );
    assert_no_receipts_or_typing(&server).await;
}

#[tokio::test]
async fn a_failed_send_retries_in_place_with_the_same_transaction_id() {
    let (server, room) = setup().await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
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

    let handle = send_text(&timeline, "please retry").await.expect("queue");
    let (txn, _) = first_local_echo(&mut stream).await;
    assert!(!txn.is_empty());

    // Wait until the queue reports the failure on that same local echo.
    let failed = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let diffs = stream.next().await?;
            for diff in diffs {
                if let VectorDiff::Set { value, .. } = diff
                    && let Some(event) = value.as_event()
                    && event.transaction_id().is_some_and(|id| id.as_str() == txn)
                    && matches!(
                        event.send_state(),
                        Some(matrix_sdk_ui::timeline::EventSendState::SendingFailed { .. })
                    )
                {
                    return Some(());
                }
            }
        }
    })
    .await;
    assert!(failed.is_ok_and(|r| r.is_some()), "failed echo timeout");

    wait_for_sends(&server, 1).await;
    retry(&timeline, &handle).await.expect("unwedge the send");

    wait_for_sends(&server, 2).await;
    let sends = send_requests(&server).await;
    assert_eq!(sends.len(), 2, "one failed + one retried send");
    assert_eq!(sends[1].1["body"], json!("please retry"));
    assert_eq!(
        sends[0].0, sends[1].0,
        "a retry must reuse the transaction id (the homeserver de-duplicates it)"
    );
    assert_eq!(sends[0].0, txn, "the retry is the echo's own txn");
    assert_no_receipts_or_typing(&server).await;
}

#[tokio::test]
async fn an_empty_body_never_reaches_the_queue() {
    let (server, room) = setup().await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    assert!(send_text(&timeline, " \n ").await.is_err());
    assert!(send_reply(&timeline, "", "$original").await.is_err());
    assert!(send_reply(&timeline, "hi", "not-an-event-id").await.is_err());
    // Nothing was queued, so the mock saw no send request at all.
    assert!(send_requests(&server).await.is_empty());
}
