//! P12: the live-write transport against matrix-sdk's **in-process** mock
//! homeserver (wiremock). Nothing here opens a session, reads the stored
//! account or reaches the network: `MatrixMockServer` listens on loopback only.
//!
//! The tests prove the properties the package is accepted on:
//! * a plain send queues exactly one `m.room.message`/`m.text` with no relation,
//!   and its local echo's transaction id is the id in the HTTP path;
//! * a reply carries the spec's `m.relates_to.m.in_reply_to` relation;
//! * a permanent failure can be retried in place, and the retry reuses the
//!   **same transaction id** (so a retried send that raced a success cannot
//!   duplicate the event);
//! * a reaction is one `m.reaction` with the `m.annotation` relation, and
//!   toggling it off redacts exactly the account's own reaction event;
//! * no receipt or typing request is ever posted by the send path.

#![cfg(feature = "live-write")]
// matrix-sdk's builder/stream types are deeply nested; the same limit
// `ui-model`'s lib uses.
#![recursion_limit = "512"]

use std::sync::Arc;
use std::time::Duration;

use booplet_ui_model::Outgoing;
use booplet_ui_model::forward::ForwardContent;
use booplet_ui_model::live_write::{
    Upload, edit_message, forward, leave_room, mark_read, react, redact_message,
    resume_pending_sends, retry, send_attachment, send_outgoing, send_reply, send_text,
    set_archived, set_favourite_order, set_marked_unread, set_muted, set_pinned, set_typing,
};
use futures_util::StreamExt;
use matrix_sdk::config::StoreConfig;
use matrix_sdk::cross_process_lock::CrossProcessLockConfig;
use matrix_sdk::ruma::events::AnySyncStateEvent;
use matrix_sdk::ruma::events::RoomAccountDataEventType;
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{event_id, mxc_uri, room_id, user_id};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use matrix_sdk::{Client, MemoryStore};
use matrix_sdk_test::{JoinedRoomBuilder, event_factory::EventFactory};
use matrix_sdk_ui::eyeball_im::VectorDiff;
use matrix_sdk_ui::timeline::{RoomExt, TimelineItem};
use serde_json::{Value, json};
use wiremock::matchers::{method, path_regex};
use wiremock::{Mock, ResponseTemplate};

/// A room whose state carries one `com.beeper.room_features` event with
/// `content` (the JSON form of bridgev2's `event.RoomFeatures`). `None` leaves
/// the room native, i.e. every capability allowed.
async fn setup_with_features(content: Option<Value>) -> (MatrixMockServer, matrix_sdk::Room) {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    server.mock_room_state_encryption().plain().mount().await;
    let room_id = room_id!("!live-write:example.org");
    let factory = EventFactory::new()
        .room(room_id)
        .sender(user_id!("@alice:example.org"));
    let mut builder = JoinedRoomBuilder::new(room_id).add_timeline_event(
        factory
            .text_msg("the original")
            .event_id(event_id!("$original"))
            .into_raw_sync(),
    );
    if let Some(content) = content {
        let raw = json!({
            "type": "com.beeper.room_features",
            "state_key": "",
            "content": content,
            "event_id": "$room-features",
            "sender": "@bridge:example.org",
            "origin_server_ts": 0,
        })
        .to_string();
        let event: Raw<AnySyncStateEvent> =
            Raw::from_json_string(raw).expect("room features state event");
        builder = builder.add_state_event(event);
    }
    let room = server.sync_room(&client, builder).await;
    (server, room)
}

async fn setup() -> (MatrixMockServer, matrix_sdk::Room) {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    // The send queue refuses to send until it knows the room's encryption
    // state; a 404 makes it park the event.
    server.mock_room_state_encryption().plain().mount().await;
    let room_id = room_id!("!live-write:example.org");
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

/// Whether any upload request was seen, at either media API version.
async fn upload_requests(server: &MatrixMockServer) -> usize {
    let requests = server.received_requests().await.expect("recorded requests");
    requests
        .iter()
        .filter(|r| {
            let path = r.url.path();
            path.contains("/upload") && !path.contains("/keys")
        })
        .count()
}

/// Wait until a request whose path contains `needle` has reached the mock.
async fn wait_for_path(server: &MatrixMockServer, needle: &str) {
    for _ in 0..200 {
        let requests = server.received_requests().await.expect("recorded requests");
        if requests.iter().any(|r| r.url.path().contains(needle)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no request path contained {needle}");
}

/// Wait until the timeline owns the synced event `event_id`.
async fn wait_for_item(timeline: &matrix_sdk_ui::timeline::Timeline, event_id: &str) {
    for _ in 0..200 {
        let found = timeline.items().await.iter().any(|item| {
            item.as_event()
                .and_then(|event| event.event_id())
                .is_some_and(|id| id.as_str() == event_id)
        });
        if found {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the timeline never received {event_id}");
}

/// Wait until `key` is aggregated as this account's own reaction on `event_id`.
async fn wait_for_own_reaction(
    timeline: &matrix_sdk_ui::timeline::Timeline,
    event_id: &str,
    key: &str,
) {
    let own = timeline.room().client().user_id().map(ToOwned::to_owned);
    for _ in 0..200 {
        let found = timeline.items().await.iter().any(|item| {
            let Some(event) = item.as_event() else {
                return false;
            };
            if !event.event_id().is_some_and(|id| id.as_str() == event_id) {
                return false;
            }
            event.content().reactions().is_some_and(|reactions| {
                reactions.get(key).is_some_and(|by_sender| {
                    own.as_ref().is_some_and(|me| by_sender.contains_key(me))
                })
            })
        });
        if found {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the timeline never aggregated {key} on {event_id}");
}

/// The `PUT /rooms/…/send/m.reaction/{txn}` requests the mock saw.
async fn reaction_sends(server: &MatrixMockServer) -> Vec<(String, Value)> {
    let requests = server.received_requests().await.expect("recorded requests");
    let mut out = Vec::new();
    for request in &requests {
        let path = request.url.path();
        if !path.contains("/send/m.reaction/") {
            continue;
        }
        let txn = path.rsplit('/').next().unwrap_or_default().to_owned();
        let body = serde_json::from_slice(&request.body).expect("JSON reaction body");
        out.push((txn, body));
    }
    out
}

/// The `PUT /rooms/…/redact/{event}/{txn}` request paths the mock saw.
async fn redact_paths(server: &MatrixMockServer) -> Vec<String> {
    let requests = server.received_requests().await.expect("recorded requests");
    requests
        .iter()
        .filter(|r| r.url.path().contains("/redact/"))
        .map(|r| r.url.path().to_owned())
        .collect()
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
    assert!(
        has_handle,
        "the echo exposes its send handle (the retry key)"
    );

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
async fn a_mention_send_carries_the_pill_and_m_mentions() {
    let (server, room) = setup().await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    let _stream = timeline.subscribe().await;
    server
        .mock_room_send()
        .ok(event_id!("$mentioned"))
        .expect(1)
        .mount()
        .await;

    let outgoing = Outgoing::with_mentions(
        "Hi Alice, ping",
        vec![booplet_core::mentions::range(3, 8, "@alice:example.org")],
        None,
    );
    send_outgoing(&timeline, &outgoing).await.expect("queue");

    wait_for_sends(&server, 1).await;
    let sends = send_requests(&server).await;
    assert_eq!(sends.len(), 1);
    let body = &sends[0].1;
    assert_eq!(body["msgtype"], json!("m.text"));
    assert_eq!(body["body"], json!("Hi Alice, ping"));
    assert_eq!(body["format"], json!("org.matrix.custom.html"));
    assert_eq!(
        body["formatted_body"],
        json!("Hi <a href=\"https://matrix.to/#/@alice:example.org\">Alice</a>, ping"),
        "the mention is a matrix.to pill: {body}"
    );
    assert_eq!(
        body["m.mentions"]["user_ids"],
        json!(["@alice:example.org"]),
        "bridgev2's connectors gate the pill on m.mentions: {body}"
    );
    assert!(
        body.get("m.relates_to").is_none(),
        "a mention send is still a plain message: {body}"
    );
    assert_no_receipts_or_typing(&server).await;
}

#[tokio::test]
async fn a_room_without_user_link_capability_gets_the_plain_body() {
    // GMessages/RCS advertises no formatting map; a mention there is only the
    // display name in `body`, which is the shape the bridge reads.
    let (server, room) =
        setup_with_features(Some(json!({"reply": 2, "formatting": {"bold": 2}}))).await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    let _stream = timeline.subscribe().await;
    server
        .mock_room_send()
        .ok(event_id!("$plain"))
        .expect(1)
        .mount()
        .await;

    let outgoing = Outgoing::with_mentions(
        "Hi Alice, ping",
        vec![booplet_core::mentions::range(3, 8, "@alice:example.org")],
        None,
    );
    send_outgoing(&timeline, &outgoing).await.expect("queue");
    wait_for_sends(&server, 1).await;
    let body = &send_requests(&server).await[0].1;
    assert_eq!(body["body"], json!("Hi Alice, ping"));
    assert!(
        body.get("formatted_body").is_none(),
        "an unsupported user pill must not be sent: {body}"
    );
    assert!(
        body.get("m.mentions").is_none(),
        "no formatting map means no mention: {body}"
    );
}

// ---------------------------------------------------------------------------
// booplet-n6t: mention pills beyond a plain text send (caption, edit, retry)
// ---------------------------------------------------------------------------

/// A mention in an attachment caption rides the media event like any other
/// message body: `formatted_body` plus `m.mentions`, with the display name in
/// `body` (the caption), under the room's `formatting.user_link` gate.
#[tokio::test]
async fn an_attachment_caption_mention_carries_the_pill_and_m_mentions() {
    let (server, room) = setup().await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    let _stream = timeline.subscribe().await;
    mock_upload_limit(&server, 1024).await;
    server
        .mock_upload()
        .ok(mxc_uri!("mxc://example.org/caption-mention"))
        .expect(1)
        .mount()
        .await;
    server
        .mock_room_send()
        .ok(event_id!("$caption-mention"))
        .expect(1)
        .mount()
        .await;

    let caption = Outgoing::with_mentions(
        "Hi Alice, look",
        vec![booplet_core::mentions::range(3, 8, "@alice:example.org")],
        None,
    );
    send_attachment(
        &timeline,
        &Upload {
            name: "holiday.png",
            mime: "image/png",
            path: None,
            bytes: Some(b"\x89PNG fake bytes for the caption"),
            caption: Some(&caption),
            in_reply_to: None,
            txn: "txn-caption-mention",
        },
    )
    .await
    .expect("queue the captioned picture");

    wait_for_sends(&server, 1).await;
    let sends = send_requests(&server).await;
    assert_eq!(sends.len(), 1, "one media event carries the caption");
    let body = &sends[0].1;
    assert_eq!(body["msgtype"], json!("m.image"), "body={body}");
    assert_eq!(body["body"], json!("Hi Alice, look"), "body={body}");
    assert_eq!(body["filename"], json!("holiday.png"), "body={body}");
    assert_eq!(body["format"], json!("org.matrix.custom.html"), "{body}");
    assert_eq!(
        body["formatted_body"],
        json!("Hi <a href=\"https://matrix.to/#/@alice:example.org\">Alice</a>, look"),
        "the caption's pill is an anchor: {body}"
    );
    assert_eq!(
        body["m.mentions"]["user_ids"],
        json!(["@alice:example.org"]),
        "bridgev2 gates the caption pill on m.mentions: {body}"
    );
    assert_no_receipts_or_typing(&server).await;
}

/// The same caption in a room with no user links degrades to the plain body:
/// the display name is what GMessages/SMS reads.
#[tokio::test]
async fn a_caption_in_a_room_without_user_links_gets_the_plain_body() {
    let (server, room) = setup_with_features(Some(json!({
        "file": {"m.image": {"caption": 2}},
        "formatting": {"bold": 2}
    })))
    .await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    mock_upload_limit(&server, 1024).await;
    server
        .mock_upload()
        .ok(mxc_uri!("mxc://example.org/caption-plain"))
        .expect(1)
        .mount()
        .await;
    server
        .mock_room_send()
        .ok(event_id!("$caption-plain"))
        .expect(1)
        .mount()
        .await;

    let caption = Outgoing::with_mentions(
        "Hi Alice, look",
        vec![booplet_core::mentions::range(3, 8, "@alice:example.org")],
        None,
    );
    send_attachment(
        &timeline,
        &Upload {
            name: "holiday.png",
            mime: "image/png",
            path: None,
            bytes: Some(b"\x89PNG fake bytes for the plain caption"),
            caption: Some(&caption),
            in_reply_to: None,
            txn: "txn-caption-plain",
        },
    )
    .await
    .expect("queue the captioned picture");

    wait_for_sends(&server, 1).await;
    let body = &send_requests(&server).await[0].1;
    assert_eq!(body["body"], json!("Hi Alice, look"), "{body}");
    assert!(
        body.get("formatted_body").is_none(),
        "no user links means no anchor: {body}"
    );
    assert!(
        body.get("m.mentions").is_none(),
        "no user links means no mention: {body}"
    );
}

/// A bridge that rejects MSC2530 captions gets the picture plus the caption as
/// its own text event; the split caption keeps the mention's rich shape.
#[tokio::test]
async fn a_split_caption_mention_keeps_its_pill() {
    let (server, room) = setup_with_features(Some(json!({
        "file": {"m.image": {"caption": -2}},
        "formatting": {"user_link": 2}
    })))
    .await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    mock_upload_limit(&server, 1024).await;
    server
        .mock_upload()
        .ok(mxc_uri!("mxc://example.org/caption-split-mention"))
        .expect(1)
        .mount()
        .await;
    server
        .mock_room_send()
        .ok(event_id!("$split-picture"))
        .up_to_n_times(1)
        .mount()
        .await;
    server
        .mock_room_send()
        .ok(event_id!("$split-caption"))
        .expect(1)
        .mount()
        .await;

    let caption = Outgoing::with_mentions(
        "Hi Alice, look",
        vec![booplet_core::mentions::range(3, 8, "@alice:example.org")],
        None,
    );
    send_attachment(
        &timeline,
        &Upload {
            name: "holiday.png",
            mime: "image/png",
            path: None,
            bytes: Some(b"\x89PNG fake bytes for the split mention"),
            caption: Some(&caption),
            in_reply_to: None,
            txn: "txn-split-caption-mention",
        },
    )
    .await
    .expect("queue the picture and its caption");

    wait_for_sends(&server, 2).await;
    let sends = send_requests(&server).await;
    assert_eq!(sends.len(), 2, "picture then caption: {sends:?}");
    assert_eq!(sends[0].1["msgtype"], json!("m.image"), "{}", sends[0].1);
    let caption = &sends[1].1;
    assert_eq!(caption["msgtype"], json!("m.text"), "{caption}");
    assert_eq!(caption["body"], json!("Hi Alice, look"), "{caption}");
    assert_eq!(
        caption["formatted_body"],
        json!("Hi <a href=\"https://matrix.to/#/@alice:example.org\">Alice</a>, look"),
        "the split caption keeps the pill: {caption}"
    );
    assert_eq!(
        caption["m.mentions"]["user_ids"],
        json!(["@alice:example.org"]),
        "{caption}"
    );
}

/// An edit's `m.new_content` carries the same pair: the new body with its
/// mention as `formatted_body` plus `m.mentions`.
#[tokio::test]
async fn an_edit_mention_lands_in_new_content_with_m_mentions() {
    let (server, room) = setup().await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    let _stream = timeline.subscribe().await;
    let own = room.client().user_id().expect("own user").to_owned();
    let factory = EventFactory::new().room(room.room_id()).sender(&own);
    server
        .sync_room(
            &room.client(),
            JoinedRoomBuilder::new(room.room_id()).add_timeline_event(
                factory
                    .text_msg("hi alice")
                    .event_id(event_id!("$editable-mention"))
                    .into_raw_sync(),
            ),
        )
        .await;
    wait_for_item(&timeline, "$editable-mention").await;
    server
        .mock_room_send()
        .ok(event_id!("$edit-mention"))
        .expect(1)
        .mount()
        .await;

    let outgoing = Outgoing::with_mentions(
        "Hi Alice, ping",
        vec![booplet_core::mentions::range(3, 8, "@alice:example.org")],
        None,
    );
    edit_message(&timeline, "$editable-mention", &outgoing)
        .await
        .expect("edit with a mention");

    wait_for_path(&server, "/send/m.room.message/").await;
    let sends = send_requests(&server).await;
    assert_eq!(sends.len(), 1, "an edit is one event");
    let body = &sends[0].1;
    assert_eq!(
        body["m.relates_to"],
        json!({ "rel_type": "m.replace", "event_id": "$editable-mention" }),
        "the edit names its target: {body}"
    );
    let new_content = &body["m.new_content"];
    assert_eq!(new_content["body"], json!("Hi Alice, ping"), "{body}");
    assert_eq!(
        new_content["formatted_body"],
        json!("Hi <a href=\"https://matrix.to/#/@alice:example.org\">Alice</a>, ping"),
        "m.new_content carries the pill: {body}"
    );
    assert_eq!(
        new_content["m.mentions"]["user_ids"],
        json!(["@alice:example.org"]),
        "m.new_content carries m.mentions: {body}"
    );
    assert_no_receipts_or_typing(&server).await;
}

/// An edit in a room with no user links degrades to the plain body, like a send.
#[tokio::test]
async fn an_edit_in_a_room_without_user_links_gets_the_plain_body() {
    let (server, room) = setup_with_features(Some(json!({
        "edit": 2,
        "formatting": {"bold": 2}
    })))
    .await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    let _stream = timeline.subscribe().await;
    let own = room.client().user_id().expect("own user").to_owned();
    let factory = EventFactory::new().room(room.room_id()).sender(&own);
    server
        .sync_room(
            &room.client(),
            JoinedRoomBuilder::new(room.room_id()).add_timeline_event(
                factory
                    .text_msg("hi alice")
                    .event_id(event_id!("$editable-plain"))
                    .into_raw_sync(),
            ),
        )
        .await;
    wait_for_item(&timeline, "$editable-plain").await;
    server
        .mock_room_send()
        .ok(event_id!("$edit-plain"))
        .expect(1)
        .mount()
        .await;

    let outgoing = Outgoing::with_mentions(
        "Hi Alice, ping",
        vec![booplet_core::mentions::range(3, 8, "@alice:example.org")],
        None,
    );
    edit_message(&timeline, "$editable-plain", &outgoing)
        .await
        .expect("edit");

    wait_for_path(&server, "/send/m.room.message/").await;
    let body = &send_requests(&server).await[0].1;
    assert_eq!(body["m.new_content"]["body"], json!("Hi Alice, ping"));
    assert!(
        body["m.new_content"].get("formatted_body").is_none(),
        "no user links means no anchor: {body}"
    );
    assert!(
        body["m.new_content"].get("m.mentions").is_none(),
        "no user links means no mention: {body}"
    );
}

/// Retrying a failed mention send keeps the rich content: the in-place retry
/// re-sends the queued event (same transaction id), so `formatted_body` and
/// `m.mentions` are byte-for-byte the first attempt's.
#[tokio::test]
async fn a_failed_mention_send_retries_with_the_same_rich_content() {
    let (server, room) = setup().await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    let (_items, mut stream) = timeline.subscribe().await;
    server
        .mock_room_send()
        .error_too_large()
        .up_to_n_times(1)
        .mount()
        .await;
    server
        .mock_room_send()
        .ok(event_id!("$retried-mention"))
        .expect(1)
        .mount()
        .await;

    let outgoing = Outgoing::with_mentions(
        "Hi Alice, ping",
        vec![booplet_core::mentions::range(3, 8, "@alice:example.org")],
        None,
    );
    let handle = send_outgoing(&timeline, &outgoing).await.expect("queue");
    let (txn, _) = first_local_echo(&mut stream).await;
    assert!(!txn.is_empty());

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
    assert_eq!(
        sends[0].0, sends[1].0,
        "the retry reuses the transaction id"
    );
    let retried = &sends[1].1;
    assert_eq!(retried["body"], json!("Hi Alice, ping"), "{retried}");
    assert_eq!(
        retried["formatted_body"],
        json!("Hi <a href=\"https://matrix.to/#/@alice:example.org\">Alice</a>, ping"),
        "the retry keeps the pill: {retried}"
    );
    assert_eq!(
        retried["m.mentions"]["user_ids"],
        json!(["@alice:example.org"]),
        "the retry keeps m.mentions: {retried}"
    );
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
        .room(room_id!("!live-write:example.org"))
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
    assert!(
        send_reply(&timeline, "hi", "not-an-event-id")
            .await
            .is_err()
    );
    // The reaction path validates its key and target before touching the SDK.
    assert!(react(&timeline, "$original", "  ").await.is_err());
    assert!(react(&timeline, "", "👍").await.is_err());
    assert!(
        react(&timeline, "$original", &"x".repeat(65))
            .await
            .is_err()
    );
    // Nothing was queued, so the mock saw no send request at all.
    assert!(send_requests(&server).await.is_empty());
    assert!(reaction_sends(&server).await.is_empty());
}

// ---------------------------------------------------------------------------
// Reactions: add, and remove only the account's own reaction
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_reaction_is_one_annotation_on_the_target_event() {
    let (server, room) = setup().await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    let _stream = timeline.subscribe().await;
    // The room was synced before the timeline existed, so deliver the target as
    // a live sync event: the timeline then owns the item id the reaction names.
    let factory = EventFactory::new()
        .room(room.room_id())
        .sender(user_id!("@alice:example.org"));
    server
        .sync_room(
            &room.client(),
            JoinedRoomBuilder::new(room.room_id()).add_timeline_event(
                factory
                    .text_msg("the original")
                    .event_id(event_id!("$original"))
                    .into_raw_sync(),
            ),
        )
        .await;
    wait_for_item(&timeline, "$original").await;
    server
        .mock_room_send()
        .ok(event_id!("$reaction"))
        .expect(1)
        .mount()
        .await;

    let added = react(&timeline, "$original", "👍")
        .await
        .expect("toggle the reaction on");
    assert!(added, "a new reaction reports that it was added");

    wait_for_path(&server, "/send/m.reaction/").await;
    let sends = reaction_sends(&server).await;
    assert_eq!(sends.len(), 1, "one reaction is one event");
    let (txn, body) = &sends[0];
    assert!(!txn.is_empty(), "the send has a transaction id");
    assert_eq!(
        body["m.relates_to"],
        json!({
            "rel_type": "m.annotation",
            "event_id": "$original",
            "key": "👍",
        }),
        "the annotation relation names the target and the emoji: {body}"
    );
    assert_no_receipts_or_typing(&server).await;
}

#[tokio::test]
async fn removing_the_own_reaction_redacts_only_that_reaction_event() {
    let (server, room) = setup().await;
    let own = room.client().user_id().expect("own user id").to_owned();
    let timeline = room.timeline_builder().build().await.expect("timeline");
    let _stream = timeline.subscribe().await;

    let factory = EventFactory::new()
        .room(room.room_id())
        .sender(user_id!("@alice:example.org"));
    server
        .sync_room(
            &room.client(),
            JoinedRoomBuilder::new(room.room_id()).add_timeline_event(
                factory
                    .text_msg("the original")
                    .event_id(event_id!("$original"))
                    .into_raw_sync(),
            ),
        )
        .await;
    wait_for_item(&timeline, "$original").await;
    // This account's own reaction, delivered by sync and aggregated onto the
    // target. Toggling it off must redact this event and nothing else.
    server
        .sync_room(
            &room.client(),
            JoinedRoomBuilder::new(room.room_id()).add_timeline_event(
                EventFactory::new()
                    .room(room.room_id())
                    .sender(&own)
                    .reaction(event_id!("$original"), "👍")
                    .event_id(event_id!("$own-reaction"))
                    .into_raw_sync(),
            ),
        )
        .await;
    wait_for_own_reaction(&timeline, "$original", "👍").await;

    server
        .mock_room_redact()
        .ok(event_id!("$redaction"))
        .expect(1)
        .mount()
        .await;

    let added = react(&timeline, "$original", "👍")
        .await
        .expect("toggle the reaction off");
    assert!(!added, "the existing own reaction is removed");

    wait_for_path(&server, "/redact/").await;
    let redacts = redact_paths(&server).await;
    assert_eq!(redacts.len(), 1, "exactly one redaction");
    assert!(
        redacts[0].contains("own-reaction"),
        "the redaction names the own reaction event, never the message: {redacts:?}"
    );
    assert!(
        !redacts[0].contains("original"),
        "the target message is not redacted: {redacts:?}"
    );
    assert!(
        reaction_sends(&server).await.is_empty(),
        "removing a reaction sends no new annotation"
    );
    assert_no_receipts_or_typing(&server).await;
}

// ---------------------------------------------------------------------------
// Batch B: one attachment plus its caption
// ---------------------------------------------------------------------------

/// Both `m.upload.size` endpoints answer with `limit`, whichever one the
/// client's supported-versions probe selects.
async fn mock_upload_limit(server: &MatrixMockServer, limit: u64) {
    server
        .mock_authenticated_media_config()
        .ok(matrix_sdk::ruma::UInt::new(limit).expect("limit fits"))
        .mount()
        .await;
    #[allow(deprecated)]
    server
        .mock_media_config()
        .ok(matrix_sdk::ruma::UInt::new(limit).expect("limit fits"))
        .mount()
        .await;
}

#[tokio::test]
async fn an_attachment_uploads_once_with_its_caption_and_filename() {
    let (server, room) = setup().await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    let (_items, mut stream) = timeline.subscribe().await;
    mock_upload_limit(&server, 1024).await;
    server
        .mock_upload()
        .ok(mxc_uri!("mxc://example.org/attachment"))
        .expect(1)
        .mount()
        .await;
    server
        .mock_room_send()
        .ok(event_id!("$attachment"))
        .expect(1)
        .mount()
        .await;

    send_attachment(
        &timeline,
        &Upload {
            name: "notes.txt",
            mime: "text/plain",
            path: None,
            bytes: Some(b"hello attachment"),
            caption: Some(&Outgoing::plain("the caption", None)),
            in_reply_to: None,
            txn: "txn-attachment-1",
        },
    )
    .await
    .expect("queue the attachment");
    let (txn, has_handle) = first_local_echo(&mut stream).await;
    assert_eq!(txn, "txn-attachment-1", "the UI's txn is the echo's txn");
    assert!(has_handle, "the echo exposes the retry handle");

    wait_for_sends(&server, 1).await;
    assert_eq!(upload_requests(&server).await, 1, "exactly one upload");
    let sends = send_requests(&server).await;
    assert_eq!(sends.len(), 1);
    let body = &sends[0].1;
    assert_eq!(body["msgtype"], json!("m.file"), "body={body}");
    assert_eq!(
        body["body"],
        json!("the caption"),
        "the composer draft is the media event's body (its caption): {body}"
    );
    assert_eq!(body["filename"], json!("notes.txt"), "body={body}");
    assert_no_receipts_or_typing(&server).await;
}

#[tokio::test]
async fn a_too_large_file_is_refused_before_any_upload() {
    let (server, room) = setup().await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    mock_upload_limit(&server, 2).await;

    let err = send_attachment(
        &timeline,
        &Upload {
            name: "big.bin",
            mime: "application/octet-stream",
            path: None,
            bytes: Some(b"more than two bytes"),
            caption: Some(&Outgoing::plain("should not leave", None)),
            in_reply_to: None,
            txn: "txn-too-large",
        },
    )
    .await
    .expect_err("the 2-byte server refuses this file");
    assert!(err.message().contains("upload limit"), "{err}");
    assert_eq!(
        upload_requests(&server).await,
        0,
        "nothing was uploaded: the size gate runs first"
    );
    assert!(send_requests(&server).await.is_empty());
}

#[tokio::test]
async fn a_failed_upload_retries_the_same_transaction_id() {
    let (server, room) = setup().await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    let (_items, mut stream) = timeline.subscribe().await;
    mock_upload_limit(&server, 1024).await;
    server
        .mock_upload()
        .ok(mxc_uri!("mxc://example.org/retry"))
        .mount()
        .await;
    server
        .mock_room_send()
        .error_too_large()
        .up_to_n_times(1)
        .mount()
        .await;
    server
        .mock_room_send()
        .ok(event_id!("$retried-attachment"))
        .expect(1)
        .mount()
        .await;

    send_attachment(
        &timeline,
        &Upload {
            name: "photo.png",
            mime: "image/png",
            path: None,
            bytes: Some(b"\x89PNG fake bytes for the path"),
            caption: Some(&Outgoing::plain("retry me", None)),
            in_reply_to: None,
            txn: "txn-retry-attachment",
        },
    )
    .await
    .expect("queue the attachment");
    let (txn, _) = first_local_echo(&mut stream).await;
    assert_eq!(txn, "txn-retry-attachment");

    // Wait for the failed echo, then unwedge the same queued event.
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
    // `Timeline::send_attachment` returns unit, so the handle comes from the
    // echo's own item — the same place the live adapter's outbox reads it (P12).
    let handle = timeline
        .items()
        .await
        .iter()
        .find_map(|item| item.as_event()?.local_echo_send_handle())
        .expect("the failed echo exposes its send handle");
    retry(&timeline, &handle).await.expect("unwedge");

    wait_for_sends(&server, 2).await;
    let sends = send_requests(&server).await;
    assert_eq!(sends.len(), 2, "one failed + one retried send");
    assert_eq!(sends[1].1["body"], json!("retry me"));
    assert_eq!(
        sends[0].0, sends[1].0,
        "a retry must reuse the transaction id"
    );
    assert_eq!(sends[0].0, "txn-retry-attachment");
    assert_eq!(
        upload_requests(&server).await,
        1,
        "the retry re-uses the uploaded media"
    );
    assert_no_receipts_or_typing(&server).await;
}

// ---------------------------------------------------------------------------
// booplet-kns: the SDK's persisted send queue across a restart
// ---------------------------------------------------------------------------

/// A client whose state store outlives it: handing the same `MemoryStore` to a
/// second client is the restart in these tests (matrix-sdk's own send-queue
/// reload test does the same).
async fn client_with_store(server: &MatrixMockServer, store: &Arc<MemoryStore>) -> Client {
    let store = store.clone();
    server
        .client_builder()
        .on_builder(move |builder| {
            builder.store_config(
                StoreConfig::new(CrossProcessLockConfig::SingleProcess).state_store(store),
            )
        })
        .build()
        .await
}

/// Wait until the store lists a local echo for `txn` in `room_id`.
async fn wait_for_stored_echo(client: &Client, room_id: &matrix_sdk::ruma::RoomId, txn: &str) {
    for _ in 0..200 {
        if let Ok(echoes) = client.send_queue().local_echoes().await
            && echoes
                .get(room_id)
                .is_some_and(|rows| rows.iter().any(|echo| echo.transaction_id.as_str() == txn))
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the queued send was never persisted for {txn}");
}

#[tokio::test]
async fn a_send_queued_before_the_restart_is_delivered_at_startup() {
    let store = Arc::new(MemoryStore::new());
    let server = MatrixMockServer::new().await;
    server.mock_room_state_encryption().plain().mount().await;
    let room_id = room_id!("!outbox-resume:example.org");
    let client = client_with_store(&server, &store).await;
    let room = server
        .sync_room(&client, JoinedRoomBuilder::new(room_id))
        .await;

    // A queue that is off persists the request but never sends it: the state a
    // crash between "queued" and "delivered" leaves behind.
    client.send_queue().set_enabled(false).await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    let (_items, mut stream) = timeline.subscribe().await;
    send_text(&timeline, "queued before the restart")
        .await
        .expect("queue the message");
    let (txn, _) = first_local_echo(&mut stream).await;
    wait_for_stored_echo(&client, room_id, &txn).await;
    assert!(
        send_requests(&server).await.is_empty(),
        "the disabled queue must not have sent anything"
    );

    // The restart: drop every handle, then open a new client on the same store.
    drop(stream);
    drop(timeline);
    drop(room);
    drop(client);
    tokio::time::sleep(Duration::from_secs(1)).await;

    server
        .mock_room_send()
        .ok(event_id!("$after-restart"))
        .up_to_n_times(1)
        .mount()
        .await;
    let restarted = client_with_store(&server, &store).await;
    resume_pending_sends(&restarted).await;
    wait_for_sends(&server, 1).await;
    let sends = send_requests(&server).await;
    assert_eq!(sends.len(), 1, "the persisted send resumed by itself");
    assert_eq!(
        sends[0].0, txn,
        "a resumed send keeps its transaction id, so the server de-duplicates"
    );
    assert_eq!(sends[0].1["body"], json!("queued before the restart"));
}

#[tokio::test]
async fn a_failed_send_from_a_previous_run_is_visible_and_retryable() {
    let store = Arc::new(MemoryStore::new());
    let server = MatrixMockServer::new().await;
    server.mock_room_state_encryption().plain().mount().await;
    let room_id = room_id!("!outbox-failed:example.org");
    let client = client_with_store(&server, &store).await;
    let room = server
        .sync_room(&client, JoinedRoomBuilder::new(room_id))
        .await;

    let timeline = room.timeline_builder().build().await.expect("timeline");
    let (_items, mut stream) = timeline.subscribe().await;
    server
        .mock_room_send()
        .error_too_large()
        .up_to_n_times(1)
        .mount()
        .await;
    send_text(&timeline, "still failed afterwards")
        .await
        .expect("queue the message");
    let (txn, _) = first_local_echo(&mut stream).await;
    wait_for_sends(&server, 1).await;
    // The failed status is written to the store with the echo; wait for the
    // timeline to show it before pulling the plug.
    for _ in 0..200 {
        let failed = timeline.items().await.iter().any(|item| {
            item.as_event().is_some_and(|event| {
                event.transaction_id().is_some_and(|id| id.as_str() == txn)
                    && matches!(
                        event.send_state(),
                        Some(matrix_sdk_ui::timeline::EventSendState::SendingFailed { .. })
                    )
            })
        });
        if failed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;

    drop(stream);
    drop(timeline);
    drop(room);
    drop(client);
    tokio::time::sleep(Duration::from_secs(1)).await;

    // Reopening the chat after the restart shows the pending row, with its send
    // handle, without any extra journal: the timeline reloads the echo.
    let restarted = client_with_store(&server, &store).await;
    let room = restarted
        .get_room(room_id)
        .expect("the store restored the room");
    let timeline = room.timeline_builder().build().await.expect("timeline");
    let echo = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(event) = timeline.items().await.iter().find_map(|item| {
                let event = item.as_event()?;
                event
                    .transaction_id()
                    .is_some_and(|id| id.as_str() == txn)
                    .then(|| event.clone())
            }) {
                return event;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the restored echo timeout");
    let handle = echo
        .local_echo_send_handle()
        .expect("a restored echo still exposes its retry handle");
    assert_eq!(
        send_requests(&server).await.len(),
        1,
        "a wedged send is not retried silently at startup"
    );

    server
        .mock_room_send()
        .ok(event_id!("$retried-after-restart"))
        .up_to_n_times(1)
        .mount()
        .await;
    retry(&timeline, &handle).await.expect("unwedge");
    wait_for_sends(&server, 2).await;
    let sends = send_requests(&server).await;
    assert_eq!(sends.len(), 2, "one failed attempt and one retry");
    assert_eq!(
        sends[0].0, sends[1].0,
        "the retry reuses the transaction id"
    );
    assert_eq!(sends[1].1["body"], json!("still failed afterwards"));
}

// ---------------------------------------------------------------------------
// booplet-doi: a captioned image where the bridge rejects MSC2530 captions
// ---------------------------------------------------------------------------

/// gmessages RCS advertises `file."m.image".caption = -2`; bridgev2 answers
/// `ErrCaptionsNotAllowed` for an `m.image` whose `filename` is set and
/// `body != filename`. The write path must send the picture alone and the
/// caption as its own `m.text` (the image keeps the UI's transaction id).
#[tokio::test]
async fn a_rejected_caption_is_split_into_the_picture_and_a_text_message() {
    let (server, room) = setup_with_features(Some(json!({
        "reply": 2,
        "file": {"m.image": {"caption": -2}}
    })))
    .await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    let (_items, mut stream) = timeline.subscribe().await;
    mock_upload_limit(&server, 1024).await;
    server
        .mock_upload()
        .ok(mxc_uri!("mxc://example.org/captioned"))
        .expect(1)
        .mount()
        .await;
    server
        .mock_room_send()
        .ok(event_id!("$picture"))
        .up_to_n_times(1)
        .mount()
        .await;
    server
        .mock_room_send()
        .ok(event_id!("$caption"))
        .expect(1)
        .mount()
        .await;

    send_attachment(
        &timeline,
        &Upload {
            name: "holiday.png",
            mime: "image/png",
            path: None,
            bytes: Some(b"\x89PNG fake bytes for the split"),
            caption: Some(&Outgoing::plain("on the beach", None)),
            in_reply_to: None,
            txn: "txn-split-caption",
        },
    )
    .await
    .expect("queue the picture and its caption");

    let (txn, _) = first_local_echo(&mut stream).await;
    assert_eq!(txn, "txn-split-caption", "the image keeps the UI's txn");

    wait_for_sends(&server, 2).await;
    assert_eq!(upload_requests(&server).await, 1, "one upload, not two");
    let sends = send_requests(&server).await;
    assert_eq!(sends.len(), 2, "picture then caption: {sends:?}");

    let picture = &sends[0].1;
    assert_eq!(picture["msgtype"], json!("m.image"), "body={picture}");
    assert_eq!(
        picture["body"],
        json!("holiday.png"),
        "no MSC2530 caption: body is the file name, not the caption"
    );
    assert!(
        picture.get("filename").is_none(),
        "bridgev2's caption check needs filename absent: {picture}"
    );
    assert!(
        picture.get("m.relates_to").is_none(),
        "no relation on a non-reply: {picture}"
    );

    let caption = &sends[1].1;
    assert_eq!(caption["msgtype"], json!("m.text"), "body={caption}");
    assert_eq!(caption["body"], json!("on the beach"), "body={caption}");
    assert!(
        caption.get("filename").is_none(),
        "the caption is a plain text message: {caption}"
    );
    assert_ne!(
        sends[0].0, sends[1].0,
        "two events never share one transaction id"
    );
    assert_no_receipts_or_typing(&server).await;
}

/// gmessages SMS/MMS advertises `caption = 2`, so the same send stays one
/// MSC2530 event (body = caption, filename = the file name).
#[tokio::test]
async fn an_accepted_caption_stays_one_msc2530_event() {
    let (server, room) = setup_with_features(Some(json!({
        "file": {"m.image": {"caption": 2}}
    })))
    .await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    mock_upload_limit(&server, 1024).await;
    server
        .mock_upload()
        .ok(mxc_uri!("mxc://example.org/sms-caption"))
        .expect(1)
        .mount()
        .await;
    server
        .mock_room_send()
        .ok(event_id!("$sms-caption"))
        .expect(1)
        .mount()
        .await;

    send_attachment(
        &timeline,
        &Upload {
            name: "holiday.png",
            mime: "image/png",
            path: None,
            bytes: Some(b"\x89PNG fake bytes for SMS"),
            caption: Some(&Outgoing::plain("on the beach", None)),
            in_reply_to: None,
            txn: "txn-msc2530",
        },
    )
    .await
    .expect("queue the captioned picture");

    wait_for_sends(&server, 1).await;
    let sends = send_requests(&server).await;
    assert_eq!(sends.len(), 1, "one event: {sends:?}");
    assert_eq!(sends[0].1["msgtype"], json!("m.image"));
    assert_eq!(sends[0].1["body"], json!("on the beach"));
    assert_eq!(sends[0].1["filename"], json!("holiday.png"));
    assert_eq!(sends[0].0, "txn-msc2530");
    assert_eq!(upload_requests(&server).await, 1);
}

/// The write path re-reads `com.beeper.room_features` and refuses an action the
/// UI should never have offered, before any request leaves the client.
#[tokio::test]
async fn unsupported_actions_are_refused_before_any_request() {
    let (server, room) = setup_with_features(Some(json!({
        "reply": 0,
        "reaction": 0,
        "edit": 0,
        "delete": 0,
        "file": {"m.image": {"caption": 2}}
    })))
    .await;
    let timeline = room.timeline_builder().build().await.expect("timeline");

    let refused = send_reply(&timeline, "hello", "$original").await;
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.message().contains("replies")),
        "a reply is refused: {refused:?}"
    );
    let refused = react(&timeline, "$original", "👍").await;
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.message().contains("reactions")),
        "a reaction is refused: {refused:?}"
    );
    let refused = edit_message(&timeline, "$original", &Outgoing::plain("rewritten", None)).await;
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.message().contains("edits")),
        "an edit is refused: {refused:?}"
    );
    let refused = redact_message(&timeline, "$original").await;
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.message().contains("deletions")),
        "a redaction is refused: {refused:?}"
    );

    // A media type with no `file` entry is bridgev2's `ErrUnsupportedMessageType`.
    let refused = send_attachment(
        &timeline,
        &Upload {
            name: "clip.mp4",
            mime: "video/mp4",
            path: None,
            bytes: Some(b"not really a video"),
            caption: None,
            in_reply_to: None,
            txn: "txn-no-video",
        },
    )
    .await;
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.message().contains("attachment")),
        "an unlisted media type is refused: {refused:?}"
    );

    assert!(
        send_requests(&server).await.is_empty(),
        "nothing reached /send"
    );
    assert_eq!(upload_requests(&server).await, 0, "nothing was uploaded");
    assert_no_receipts_or_typing(&server).await;
}

// ---------------------------------------------------------------------------
// The rest of the write build: receipts, typing, edits/redactions, inbox
// writes and leaving. Still the in-process mock homeserver only.
// ---------------------------------------------------------------------------

/// Mount a successful empty response for one method/path pair.
async fn mount_ok(server: &MatrixMockServer, verb: &str, path: &str) {
    Mock::given(method(verb))
        .and(path_regex(path))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(server)
        .await;
}

/// The first recorded request whose path contains `needle`.
async fn request_with(server: &MatrixMockServer, needle: &str) -> wiremock::Request {
    for _ in 0..200 {
        let requests = server.received_requests().await.expect("recorded requests");
        if let Some(request) = requests.iter().find(|r| r.url.path().contains(needle)) {
            return request.clone();
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no request path contained {needle}");
}

#[tokio::test]
async fn marking_read_posts_one_read_marker_with_both_markers() {
    let (server, room) = setup().await;
    server.mock_send_read_markers().ok().expect(1).mount().await;

    mark_read(&room, "$original", false)
        .await
        .expect("mark read");

    let request = request_with(&server, "/read_markers").await;
    let body: Value = serde_json::from_slice(&request.body).expect("JSON read marker");
    assert_eq!(body["m.read"], json!("$original"), "{body}");
    assert_eq!(body["m.fully_read"], json!("$original"), "{body}");
    assert!(
        body.get("m.read.private").is_none(),
        "a public receipt must not also send the private one: {body}"
    );
}

/// "Send read receipts" off: the position still syncs to this account's own
/// devices, but the other side is never told.
#[tokio::test]
async fn a_private_read_marker_omits_the_public_receipt() {
    let (server, room) = setup().await;
    server.mock_send_read_markers().ok().expect(1).mount().await;

    mark_read(&room, "$original", true)
        .await
        .expect("mark read privately");

    let request = request_with(&server, "/read_markers").await;
    let body: Value = serde_json::from_slice(&request.body).expect("JSON read marker");
    assert_eq!(body["m.read.private"], json!("$original"), "{body}");
    assert_eq!(body["m.fully_read"], json!("$original"), "{body}");
    assert!(
        body.get("m.read").is_none(),
        "the public receipt is what the other side sees: {body}"
    );
}

#[tokio::test]
async fn a_typing_notice_is_one_typing_request() {
    let (server, room) = setup().await;
    mount_ok(&server, "PUT", r"^/_matrix/client/v3/rooms/.*/typing/.*").await;

    set_typing(&room, true).await.expect("typing on");

    let request = request_with(&server, "/typing/").await;
    let body: Value = serde_json::from_slice(&request.body).expect("JSON typing body");
    assert_eq!(body["typing"], json!(true), "{body}");
}

#[tokio::test]
async fn archiving_writes_beeper_inbox_done_with_a_timestamp() {
    let (server, room) = setup().await;
    let event_type = RoomAccountDataEventType::from("com.beeper.inbox.done");
    server
        .mock_set_room_account_data(event_type)
        .ok()
        .expect(1)
        .mount()
        .await;

    set_archived(&room, true).await.expect("archive");

    let request = request_with(&server, "/account_data/com.beeper.inbox.done").await;
    assert_eq!(request.method, wiremock::http::Method::PUT);
    let body: Value = serde_json::from_slice(&request.body).expect("JSON inbox.done");
    assert!(
        body["updated_ts"].as_i64().unwrap_or(0) > 0,
        "archiving names when it happened: {body}"
    );
}

#[tokio::test]
async fn pinning_uses_the_favourite_tag_and_unpinning_deletes_it() {
    let (server, room) = setup().await;
    mount_ok(
        &server,
        "PUT",
        r"^/_matrix/client/v3/user/.*/rooms/.*/tags/m\.favourite$",
    )
    .await;
    mount_ok(
        &server,
        "DELETE",
        r"^/_matrix/client/v3/user/.*/rooms/.*/tags/m\.favourite$",
    )
    .await;

    set_pinned(&room, true).await.expect("pin");
    set_pinned(&room, false).await.expect("unpin");

    let requests = server.received_requests().await.expect("recorded requests");
    let tag: Vec<_> = requests
        .iter()
        .filter(|r| r.url.path().ends_with("/tags/m.favourite"))
        .collect();
    assert_eq!(tag.len(), 2, "one add and one remove: {tag:?}");
    assert!(tag.iter().any(|r| r.method == wiremock::http::Method::PUT));
    assert!(
        tag.iter()
            .any(|r| r.method == wiremock::http::Method::DELETE)
    );
}

/// Mute is two halves: Beeper's account data for the Beeper UI, and the
/// room-scoped push rule (`global`/`room`/`{roomId}`, no actions) that makes
/// the homeserver stop pushing to clients that ignore `com.beeper.mute`.
#[tokio::test]
async fn muting_writes_beeper_mute_and_its_room_push_rule() {
    let (server, room) = setup().await;
    let event_type = RoomAccountDataEventType::from("com.beeper.mute");
    server
        .mock_set_room_account_data(event_type)
        .ok()
        .expect(2)
        .mount()
        .await;
    mount_ok(
        &server,
        "PUT",
        r"^/_matrix/client/v3/pushrules/global/room/[^/]+$",
    )
    .await;
    mount_ok(
        &server,
        "PUT",
        r"^/_matrix/client/v3/pushrules/global/room/[^/]+/enabled$",
    )
    .await;
    mount_ok(
        &server,
        "DELETE",
        r"^/_matrix/client/v3/pushrules/global/room/[^/]+$",
    )
    .await;

    set_muted(&room, true).await.expect("mute");
    set_muted(&room, false).await.expect("unmute");

    let requests = server.received_requests().await.expect("recorded requests");
    let writes: Vec<Value> = requests
        .iter()
        .filter(|r| r.url.path().contains("/account_data/com.beeper.mute"))
        .map(|r| serde_json::from_slice(&r.body).expect("JSON mute"))
        .collect();
    assert_eq!(writes.len(), 2, "one mute and one unmute: {writes:?}");
    assert_eq!(writes[0]["muted_until"], json!(-1), "mute forever");
    assert_eq!(writes[1], json!({}), "unmute writes empty content");

    // The rule half: create with "do nothing" actions, enable it (a rule
    // re-created over a disabled one stays disabled), delete it on unmute.
    let rules: Vec<_> = requests
        .iter()
        .filter(|r| r.url.path().contains("/pushrules/global/room/"))
        .collect();
    assert_eq!(rules.len(), 3, "create, enable, delete: {rules:?}");
    let create = rules
        .iter()
        .find(|r| r.method == wiremock::http::Method::PUT && !r.url.path().ends_with("/enabled"))
        .expect("the rule creation");
    assert_eq!(
        serde_json::from_slice::<Value>(&create.body).expect("JSON push rule"),
        json!({ "actions": [] }),
        "an empty action list is 'match this room, notify nobody'"
    );
    let enable = rules
        .iter()
        .find(|r| r.url.path().ends_with("/enabled"))
        .expect("the enable call");
    assert_eq!(
        serde_json::from_slice::<Value>(&enable.body).expect("JSON enabled"),
        json!({ "enabled": true })
    );
    assert!(
        rules
            .iter()
            .any(|r| r.method == wiremock::http::Method::DELETE),
        "unmute deletes the rule"
    );
}

/// A room that was never muted here (or whose rule another client already
/// removed) is unmuted, not an error: `M_NOT_FOUND` on the delete is success.
#[tokio::test]
async fn unmuting_a_room_without_a_push_rule_is_not_an_error() {
    let (server, room) = setup().await;
    let event_type = RoomAccountDataEventType::from("com.beeper.mute");
    server
        .mock_set_room_account_data(event_type)
        .ok()
        .expect(1)
        .mount()
        .await;
    Mock::given(method("DELETE"))
        .and(path_regex(
            r"^/_matrix/client/v3/pushrules/global/room/[^/]+$",
        ))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "errcode": "M_NOT_FOUND",
            "error": "No such rule",
        })))
        .mount(&server)
        .await;

    set_muted(&room, false).await.expect("already unmuted");
}

#[tokio::test]
async fn marking_unread_writes_m_marked_unread() {
    let (server, room) = setup().await;
    let event_type = RoomAccountDataEventType::from("m.marked_unread");
    server
        .mock_set_room_account_data(event_type)
        .ok()
        .expect(1)
        .mount()
        .await;

    set_marked_unread(&room, true).await.expect("mark unread");

    let request = request_with(&server, "/account_data/m.marked_unread").await;
    let body: Value = serde_json::from_slice(&request.body).expect("JSON marked unread");
    assert_eq!(body["unread"], json!(true), "{body}");
}

#[tokio::test]
async fn leaving_room_posts_the_leave_endpoint() {
    let (server, room) = setup().await;
    server
        .mock_room_leave()
        .ok(room.room_id())
        .expect(1)
        .mount()
        .await;

    leave_room(&room).await.expect("leave");
}

#[tokio::test]
async fn editing_a_message_from_somebody_else_is_refused_before_any_request() {
    let (server, room) = setup().await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    let _stream = timeline.subscribe().await;
    let factory = EventFactory::new()
        .room(room.room_id())
        .sender(user_id!("@mallory:example.org"));
    server
        .sync_room(
            &room.client(),
            JoinedRoomBuilder::new(room.room_id()).add_timeline_event(
                factory
                    .text_msg("not yours")
                    .event_id(event_id!("$bobs"))
                    .into_raw_sync(),
            ),
        )
        .await;
    wait_for_item(&timeline, "$bobs").await;

    let refused = edit_message(&timeline, "$bobs", &Outgoing::plain("rewritten", None)).await;
    assert!(refused.is_err(), "another sender's message is not editable");
    let refused = redact_message(&timeline, "$bobs").await;
    assert!(
        refused.is_err(),
        "another sender's message is not redactable"
    );
    assert!(send_requests(&server).await.is_empty());
    let requests = server.received_requests().await.expect("recorded requests");
    assert!(
        !requests.iter().any(|r| r.url.path().contains("/redact/")),
        "no redaction reached the server"
    );
}

#[tokio::test]
async fn redacting_your_own_message_posts_one_redaction() {
    let (server, room) = setup().await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    let _stream = timeline.subscribe().await;
    let own = room.client().user_id().expect("own user").to_owned();
    let factory = EventFactory::new().room(room.room_id()).sender(&own);
    server
        .sync_room(
            &room.client(),
            JoinedRoomBuilder::new(room.room_id()).add_timeline_event(
                factory
                    .text_msg("delete me")
                    .event_id(event_id!("$mine"))
                    .into_raw_sync(),
            ),
        )
        .await;
    wait_for_item(&timeline, "$mine").await;
    server
        .mock_room_redact()
        .ok(event_id!("$redaction"))
        .expect(1)
        .mount()
        .await;

    redact_message(&timeline, "$mine").await.expect("redact");
    request_with(&server, "/redact/").await;
}

#[tokio::test]
async fn editing_your_own_message_sends_an_m_replace() {
    let (server, room) = setup().await;
    let timeline = room.timeline_builder().build().await.expect("timeline");
    let _stream = timeline.subscribe().await;
    let own = room.client().user_id().expect("own user").to_owned();
    let factory = EventFactory::new().room(room.room_id()).sender(&own);
    server
        .sync_room(
            &room.client(),
            JoinedRoomBuilder::new(room.room_id()).add_timeline_event(
                factory
                    .text_msg("frist")
                    .event_id(event_id!("$editable"))
                    .into_raw_sync(),
            ),
        )
        .await;
    wait_for_item(&timeline, "$editable").await;
    server
        .mock_room_send()
        .ok(event_id!("$edit"))
        .expect(1)
        .mount()
        .await;

    edit_message(&timeline, "$editable", &Outgoing::plain("fixed", None))
        .await
        .expect("edit");

    wait_for_path(&server, "/send/m.room.message/").await;
    let sends = send_requests(&server).await;
    assert_eq!(sends.len(), 1, "an edit is one event");
    let body = &sends[0].1;
    assert_eq!(
        body["m.relates_to"],
        json!({ "rel_type": "m.replace", "event_id": "$editable" }),
        "an edit names its target: {body}"
    );
    assert_eq!(
        body["m.new_content"]["body"],
        json!("fixed"),
        "the replacement carries the new text: {body}"
    );
}

// ---------------------------------------------------------------------------
// Forwarding (booplet-njt)
// ---------------------------------------------------------------------------

/// A forwarded image is one `m.room.message` whose `url`/`file`/`info` are the
/// source event's: the same blob, no upload, and neither the reply relation nor
/// its fallback follows the copy.
#[tokio::test]
async fn forwarding_an_image_reuses_the_blob_and_strips_the_reply() {
    let (server, room) = setup().await;
    server
        .mock_room_send()
        .ok(event_id!("$forwarded"))
        .expect(1)
        .mount()
        .await;

    let content = json!({
        "msgtype": "m.image",
        "body": "> <@alice:example.org> the original picture\n\nlook at this",
        "filename": "sunset.jpg",
        "url": "mxc://beeper.com/sunset",
        "m.relates_to": {
            "m.in_reply_to": {"event_id": "$original"}
        },
        "info": {"w": 800, "h": 600, "mimetype": "image/jpeg", "size": 1234},
    });
    let shaped = ForwardContent::from_message(&content).expect("forwardable image");

    forward(&room, &shaped).await.expect("forward");

    wait_for_sends(&server, 1).await;
    let sends = send_requests(&server).await;
    assert_eq!(sends.len(), 1, "a forward is exactly one event");
    let body = &sends[0].1;
    assert_eq!(body["msgtype"], json!("m.image"));
    assert_eq!(
        body["body"],
        json!("look at this"),
        "the reply fallback is gone: {body}"
    );
    assert_eq!(
        body["url"],
        json!("mxc://beeper.com/sunset"),
        "the source blob is reused, not re-uploaded: {body}"
    );
    assert_eq!(
        body["info"],
        json!({"w": 800, "h": 600, "mimetype": "image/jpeg", "size": 1234})
    );
    assert!(
        body.get("m.relates_to").is_none(),
        "a forward is a new message, not a relation: {body}"
    );
    assert_eq!(
        upload_requests(&server).await,
        0,
        "forwarding must not upload the blob again"
    );
}

/// The target's `com.beeper.room_features` is re-read here: a video the bridge
/// does not list is refused before any send request is posted.
#[tokio::test]
async fn a_target_without_the_media_type_refuses_and_sends_nothing() {
    let (server, room) = setup_with_features(Some(json!({
        "file": {"m.image": {"caption": 2}}
    })))
    .await;
    let content = json!({
        "msgtype": "m.video",
        "body": "clip.mp4",
        "url": "mxc://beeper.com/clip",
    });
    let shaped = ForwardContent::from_message(&content).expect("forwardable video");

    let refused = forward(&room, &shaped).await;
    assert!(refused.is_err(), "an unlisted media type is refused");
    assert_eq!(
        send_requests(&server).await.len(),
        0,
        "a refused forward posts nothing"
    );
}

/// A multi-target forward is one `send_raw` per target room, so two checked
/// chats post two events (and no upload: the copy reuses the source blob).
#[tokio::test]
async fn forwarding_to_two_targets_posts_one_event_to_each_room() {
    let (server, first) = setup().await;
    let client = first.client().clone();
    let second_id = room_id!("!second:example.org");
    let second = server
        .sync_room(&client, JoinedRoomBuilder::new(second_id))
        .await;
    server
        .mock_room_send()
        .ok(event_id!("$forwarded"))
        .expect(2)
        .mount()
        .await;
    let shaped = ForwardContent::from_message(&json!({
        "msgtype": "m.text",
        "body": "hello",
    }))
    .expect("forwardable text");

    forward(&first, &shaped).await.expect("first target");
    forward(&second, &shaped).await.expect("second target");

    wait_for_sends(&server, 2).await;
    let requests = server.received_requests().await.expect("recorded requests");
    let mut rooms: Vec<String> = requests
        .iter()
        .map(|request| request.url.path().to_owned())
        .filter(|path| path.contains("/send/m.room.message"))
        .collect();
    rooms.sort();
    assert_eq!(rooms.len(), 2, "one event per target: {rooms:?}");
    assert!(
        rooms.iter().any(|path| path.contains("live-write")),
        "the first room got one: {rooms:?}"
    );
    assert!(
        rooms.iter().any(|path| path.contains("second")),
        "the second room got one: {rooms:?}"
    );
    assert_eq!(
        upload_requests(&server).await,
        0,
        "a forward never re-uploads the blob"
    );
}

/// A favourite reorder is one `m.favourite` tag write whose body is the new
/// `order`; Beeper Desktop and mobile read the same field.
#[tokio::test]
async fn reordering_a_favourite_writes_the_tag_order() {
    let (server, room) = setup().await;
    mount_ok(
        &server,
        "PUT",
        r"^/_matrix/client/v3/user/.*/rooms/.*/tags/m\.favourite$",
    )
    .await;

    set_favourite_order(&room, 0.75).await.expect("order");

    let request = request_with(&server, "/tags/m.favourite").await;
    assert_eq!(request.method, wiremock::http::Method::PUT);
    let body: Value = serde_json::from_slice(&request.body).expect("JSON tag");
    assert_eq!(
        body,
        json!({"order": 0.75}),
        "the tag carries the midpoint/renormalised order: {body}"
    );
}

#[tokio::test]
async fn a_favourite_order_outside_the_unit_interval_is_refused_locally() {
    let (server, room) = setup().await;
    for order in [-0.1, 1.5, f64::NAN] {
        assert!(
            set_favourite_order(&room, order).await.is_err(),
            "{order} is not a Matrix tag order"
        );
    }
    let requests = server.received_requests().await.expect("recorded requests");
    assert!(
        !requests
            .iter()
            .any(|request| request.url.path().contains("/tags/")),
        "a refused order posts nothing"
    );
}
