//! Classic-sync room-list diffs, ordering and preview extraction.
//!
//! The preview tests use raw event JSON (no Matrix client); the model tests use
//! `tests/fixtures/roomlist/rows.json` so classification/serialisation changes
//! are caught.

use booplet_core::classify::ChatType;
use booplet_core::roomlist::{
    RoomDiff, RoomListModel, RoomRow, arrival_from, live_arrivals, message_preview_from_json,
    network_counts, per_message_displayname, preview_from_events,
};
use serde_json::json;

fn fixture() -> Vec<RoomRow> {
    let raw = include_str!("fixtures/roomlist/rows.json");
    serde_json::from_str(raw).expect("room-list fixture")
}

#[test]
fn seed_sorts_pinned_first_then_recency() {
    let mut model = RoomListModel::new();
    let diffs = model.seed(fixture());
    assert_eq!(diffs.len(), 1);
    let RoomDiff::Reset(rows) = &diffs[0] else {
        panic!("seed must emit one Reset");
    };
    let ids: Vec<&str> = rows.iter().map(|row| row.room_id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "!pinned:beeper.local",
            "!recent:beeper.local",
            "!plain:beeper.local",
            "!low:beeper.local",
            "!archived:beeper.local",
            "!space:beeper.com",
        ]
    );
    // The pinned row wins even though it is not the most recent.
    assert!(rows[0].pinned);
    assert!(rows[1].ts_ms > rows[0].ts_ms);
}

#[test]
fn inbox_filter_excludes_hidden_archive_low_and_spaces() {
    let rows = fixture();
    let visible: Vec<&str> = rows
        .iter()
        .filter(|row| row.in_inbox())
        .map(|row| row.room_id.as_str())
        .collect();
    assert_eq!(
        visible,
        [
            "!pinned:beeper.local",
            "!recent:beeper.local",
            "!plain:beeper.local",
        ]
    );
    assert_eq!(
        network_counts(&rows),
        vec![
            ("linkedin".to_owned(), 1),
            ("signal".to_owned(), 1),
            ("whatsapp".to_owned(), 1),
        ]
    );
}

#[test]
fn upsert_is_incremental_and_idempotent() {
    let mut model = RoomListModel::new();
    model.seed(fixture());

    // Re-applying identical rows must not touch the UI.
    let diffs = model.upsert(fixture());
    assert!(diffs.is_empty(), "unchanged rows produced {diffs:?}");

    let mut row = fixture()
        .into_iter()
        .find(|row| row.room_id == "!plain:beeper.local")
        .unwrap();
    row.ts_ms += 60_000;
    row.preview = Some("Newest message".to_owned());
    let diffs = model.upsert([row]);
    assert_eq!(diffs.len(), 1);
    let RoomDiff::Updated(updated) = &diffs[0] else {
        panic!("expected Updated, got {diffs:?}");
    };
    assert_eq!(updated.preview.as_deref(), Some("Newest message"));
    assert_eq!(
        model.get("!plain:beeper.local").unwrap().ts_ms,
        1_699_000_060_000
    );
}

#[test]
fn an_update_without_preview_keeps_the_cached_one() {
    let mut model = RoomListModel::new();
    model.seed(fixture());
    let mut row = fixture()
        .into_iter()
        .find(|row| row.room_id == "!pinned:beeper.local")
        .unwrap();
    row.ts_ms += 1_000;
    row.preview = None;
    row.preview_sender = None;
    row.preview_checked = false;
    let diffs = model.upsert([row]);
    let RoomDiff::Updated(updated) = &diffs[0] else {
        panic!("expected Updated");
    };
    assert_eq!(updated.preview.as_deref(), Some("Dinner at 7"));
    assert!(updated.preview_checked);
}

#[test]
fn a_store_rebuild_without_a_name_keeps_the_cached_name() {
    let mut model = RoomListModel::new();
    model.seed(fixture());
    let mut row = model.get("!plain:beeper.local").unwrap().clone();
    // A store read that only has the room id must not replace "Alex Doe".
    row.name = row.room_id.clone();
    row.preview = None;
    let diffs = model.upsert([row]);
    // Merging restores the cached name/preview, so nothing changed on screen.
    assert!(diffs.is_empty(), "unexpected diff: {diffs:?}");
    assert_eq!(model.get("!plain:beeper.local").unwrap().name, "Alex Doe");
}

#[test]
fn utd_replaces_a_stale_body_with_a_quiet_state() {
    let mut model = RoomListModel::new();
    model.seed(fixture());
    let mut row = model.get("!plain:beeper.local").unwrap().clone();
    row.preview = None;
    row.preview_utd = true;
    row.preview_checked = true;
    let diffs = model.upsert([row]);
    let RoomDiff::Updated(updated) = &diffs[0] else {
        panic!("expected Updated");
    };
    assert_eq!(updated.preview, None);
    assert!(updated.preview_utd);
}

#[test]
fn removals_produce_a_single_diff() {
    let mut model = RoomListModel::new();
    model.seed(fixture());
    let diff = model.remove("!space:beeper.com").expect("removed");
    assert_eq!(
        diff,
        RoomDiff::Removed {
            room_id: "!space:beeper.com".to_owned()
        }
    );
    assert!(model.remove("!space:beeper.com").is_none());
    assert_eq!(model.len(), 5);
}

#[test]
fn added_rows_appear_once() {
    let mut model = RoomListModel::new();
    model.seed(fixture());
    let mut row = fixture()[0].clone();
    row.room_id = "!fresh:beeper.local".to_owned();
    row.name = "Fresh".to_owned();
    let diffs = model.upsert([row.clone(), row]);
    assert_eq!(diffs.len(), 1);
    assert!(matches!(diffs[0], RoomDiff::Added(_)));
    assert_eq!(model.len(), 7);
}

#[test]
fn previews_cover_text_media_edits_and_redactions() {
    let text = json!({
        "type": "m.room.message",
        "content": {"msgtype": "m.text", "body": "hello\nworld"}
    });
    assert_eq!(
        message_preview_from_json(&text).as_deref(),
        Some("hello world")
    );

    let image = json!({
        "type": "m.room.message",
        "content": {"msgtype": "m.image", "body": "sunset.jpg"}
    });
    assert_eq!(
        message_preview_from_json(&image).as_deref(),
        Some("[photo] sunset.jpg")
    );

    let voice = json!({
        "type": "m.room.message",
        "content": {"msgtype": "m.audio", "body": "0:04", "org.matrix.msc3245.voice": {}}
    });
    assert_eq!(
        message_preview_from_json(&voice).as_deref(),
        Some("[voice message]")
    );

    let sticker = json!({
        "type": "m.sticker",
        "content": {"body": "wave", "url": "mxc://example/sticker"}
    });
    assert_eq!(
        message_preview_from_json(&sticker).as_deref(),
        Some("[sticker]")
    );

    let edit = json!({
        "type": "m.room.message",
        "content": {"msgtype": "m.text", "body": "* old", "m.new_content": {"msgtype": "m.text", "body": "new"}}
    });
    assert_eq!(message_preview_from_json(&edit).as_deref(), Some("new"));

    let redacted = json!({"type": "m.room.redaction", "content": {}});
    assert_eq!(
        message_preview_from_json(&redacted).as_deref(),
        Some("Message deleted")
    );
}

#[test]
fn non_message_events_are_skipped_for_previews() {
    for raw in [
        json!({"type": "com.beeper.room_features", "content": {}}),
        json!({"type": "m.reaction", "content": {"m.relates_to": {}}}),
        json!({"type": "m.room.member", "content": {"membership": "join"}}),
        json!({"type": "m.room.encrypted", "content": {"algorithm": "m.megolm.v1.aes-sha2"}}),
    ] {
        assert_eq!(
            message_preview_from_json(&raw),
            None,
            "unexpected preview for {raw}"
        );
    }
}

#[test]
fn per_message_profile_prefix_is_stripped() {
    let message = json!({
        "type": "m.room.message",
        "content": {
            "msgtype": "m.text",
            "body": "Deploy Bot: shipped v1.2",
            "com.beeper.per_message_profile": {"displayname": "Deploy Bot"}
        }
    });
    assert_eq!(
        message_preview_from_json(&message).as_deref(),
        Some("shipped v1.2")
    );
    assert_eq!(
        per_message_displayname(&message).as_deref(),
        Some("Deploy Bot"),
        "the event profile is a sender-name source for the inbox"
    );
}

#[test]
fn a_message_preview_carries_its_beeper_sender_name() {
    let event = timeline_event(
        "m.room.message",
        1_000,
        json!({
            "msgtype": "m.text",
            "body": "Sheila: hello",
            "com.beeper.per_message_profile": {"displayname": "Sheila"}
        }),
    );
    let preview = preview_from_events(&[event], "@me:test").expect("preview");
    assert_eq!(preview.sender.as_deref(), Some("@alice:test"));
    assert_eq!(preview.sender_name.as_deref(), Some("Sheila"));
}

#[test]
fn preview_lines_follow_beeper_prefix_rules() {
    use booplet_core::classify::ChatType;
    use booplet_core::roomlist::preview_line;

    assert_eq!(
        preview_line("Dinner at 7", Some("Alex"), false, ChatType::Dm),
        "Dinner at 7"
    );
    assert_eq!(
        preview_line("Dinner at 7", None, true, ChatType::Dm),
        "You: Dinner at 7"
    );
    assert_eq!(
        preview_line("See you", Some("Alex"), false, ChatType::Group),
        "Alex: See you"
    );
    // A ghost id that leaked into the display field is neutralised.
    assert_eq!(
        preview_line(
            "See you",
            Some("@signal_c7975360-26a0-4f64-a51d-737534d3bb21:beeper.local"),
            false,
            ChatType::Group
        ),
        "Someone: See you"
    );
}

// ---------------------------------------------------------------------------
// Inbox ordering: only real messages move a chat
// ---------------------------------------------------------------------------

fn timeline_event(
    event_type: &str,
    ts: i64,
    content: serde_json::Value,
) -> matrix_sdk::deserialized_responses::TimelineEvent {
    use matrix_sdk::deserialized_responses::TimelineEvent;
    use matrix_sdk::ruma::events::AnySyncTimelineEvent;
    use matrix_sdk::ruma::serde::Raw;

    let json = json!({
        "type": event_type,
        "event_id": format!("$e{ts}:test"),
        "sender": "@alice:test",
        "origin_server_ts": ts,
        "content": content,
    });
    let raw: Raw<AnySyncTimelineEvent> = Raw::new(&json).expect("raw event").cast_unchecked();
    TimelineEvent::from_plaintext(raw)
}

fn message(ts: i64, body: &str) -> matrix_sdk::deserialized_responses::TimelineEvent {
    timeline_event(
        "m.room.message",
        ts,
        json!({"msgtype": "m.text", "body": body}),
    )
}

#[test]
fn state_and_membership_events_do_not_move_the_inbox() {
    use booplet_core::roomlist::{newest_message_ts, preview_from_events};

    let events = [
        message(1_000, "hello"),
        timeline_event("m.room.name", 3_000, json!({"name": "Renamed"})),
        timeline_event(
            "m.room.member",
            4_000,
            json!({"membership": "join", "displayname": "Bob"}),
        ),
        timeline_event("com.beeper.room_features", 5_000, json!({})),
    ];
    assert_eq!(newest_message_ts(&events), 1_000);
    let preview = preview_from_events(&events, "@me:test").expect("message preview");
    assert_eq!(preview.body, "hello");
    assert_eq!(preview.sort_ts_ms, Some(1_000));
}

#[test]
fn reactions_and_edits_do_not_move_the_inbox() {
    use booplet_core::roomlist::{newest_message_ts, preview_from_events};

    let events = [
        message(1_000, "old"),
        timeline_event(
            "m.reaction",
            2_000,
            json!({"m.relates_to": {"rel_type": "m.annotation", "event_id": "$e1000:test", "key": "👍"}}),
        ),
        timeline_event(
            "m.room.message",
            3_000,
            json!({
                "msgtype": "m.text",
                "body": "* new",
                "m.new_content": {"msgtype": "m.text", "body": "new"},
                "m.relates_to": {"rel_type": "m.replace", "event_id": "$e1000:test"},
            }),
        ),
    ];
    assert_eq!(
        newest_message_ts(&events),
        1_000,
        "edits/reactions must not bump"
    );
    let preview = preview_from_events(&events, "@me:test").expect("edited preview");
    assert_eq!(
        preview.body, "new",
        "the edit still updates the preview text"
    );
    assert_eq!(preview.sort_ts_ms, None, "edit timestamp is not a sort key");
    assert_eq!(preview.ts_ms, Some(3_000));
}

#[test]
fn a_new_message_moves_the_chat() {
    use booplet_core::roomlist::{newest_message_ts, preview_from_events};

    let events = [message(1_000, "one"), message(5_000, "two")];
    assert_eq!(newest_message_ts(&events), 5_000);
    let preview = preview_from_events(&events, "@me:test").expect("preview");
    assert_eq!(preview.body, "two");
    assert_eq!(preview.sort_ts_ms, Some(5_000));
}

#[test]
fn redactions_and_bridge_notices_do_not_move_the_inbox() {
    use booplet_core::roomlist::newest_message_ts;

    let events = [
        message(1_000, "hello"),
        timeline_event("m.room.redaction", 2_000, json!({"redacts": "$e1000:test"})),
        timeline_event(
            "m.room.message",
            3_000,
            json!({
                "msgtype": "m.notice",
                "body": "State update for WhatsApp: CONNECTING",
                "fi.mau.bridge_state": {"state": "CONNECTING"},
            }),
        ),
    ];
    assert_eq!(newest_message_ts(&events), 1_000);
}

#[test]
fn stickers_count_as_messages() {
    use booplet_core::roomlist::newest_message_ts;

    let events = [
        message(1_000, "hello"),
        timeline_event(
            "m.sticker",
            2_000,
            json!({"body": "wave", "url": "mxc://x/y"}),
        ),
    ];
    assert_eq!(newest_message_ts(&events), 2_000);
}

#[test]
fn a_room_without_a_message_sorts_last_not_first() {
    let mut model = RoomListModel::new();
    model.seed(fixture());
    let mut empty = fixture()
        .into_iter()
        .find(|row| row.room_id == "!plain:beeper.local")
        .unwrap();
    empty.room_id = "!empty:beeper.local".to_owned();
    empty.ts_ms = 0;
    empty.preview = None;
    empty.preview_ts_ms = None;
    empty.pinned = false;
    model.upsert([empty]);
    let rows = model.snapshot();
    assert_eq!(rows.last().unwrap().room_id, "!empty:beeper.local");
}

// ---------------------------------------------------------------------------
// Arrivals (booplet-184): what earns a desktop notification
// ---------------------------------------------------------------------------

fn row(id: &str) -> RoomRow {
    fixture()
        .into_iter()
        .find(|row| row.room_id == id)
        .expect("fixture row")
}

/// The DM row, a new message 60 s after the fixture's.
fn moved(row: &RoomRow) -> RoomRow {
    let mut next = row.clone();
    next.ts_ms += 60_000;
    next.preview_ts_ms = Some(next.ts_ms);
    next.preview = Some("on my way".into());
    next
}

#[test]
fn a_newer_message_is_an_arrival_and_an_unchanged_row_is_not() {
    let old = row("!plain:beeper.local");
    let mut next = moved(&old);
    let arrival = arrival_from(Some(&old), &next).expect("a moved ts_ms is an arrival");
    assert_eq!(arrival.room_id, old.room_id);
    assert_eq!(arrival.name, "Alex Doe");
    assert_eq!(arrival.chat_type, ChatType::Dm);
    assert_eq!(arrival.network.as_deref(), Some("linkedin"));
    assert_eq!(arrival.body.as_deref(), Some("on my way"));
    assert!(!arrival.utd && !arrival.mention && !arrival.muted);

    // The same row again (a receipt, an edit, a reaction): no arrival.
    assert!(arrival_from(Some(&next), &next).is_none());
    // An older newest message never moves the row backwards into an arrival.
    assert!(arrival_from(Some(&next), &old).is_none());
}

#[test]
fn our_own_echo_a_redaction_and_a_silent_row_are_not_arrivals() {
    let old = row("!plain:beeper.local");

    let mut own = moved(&old);
    own.preview_own = true;
    assert!(
        arrival_from(Some(&old), &own).is_none(),
        "another device's send"
    );

    let mut deleted = moved(&old);
    deleted.preview_deleted = true;
    assert!(
        arrival_from(Some(&old), &deleted).is_none(),
        "redacted newest"
    );

    let mut hidden = moved(&old);
    hidden.hidden = true;
    assert!(arrival_from(Some(&old), &hidden).is_none(), "hidden room");

    let space = row("!space:beeper.com");
    assert!(
        arrival_from(None, &space).is_none(),
        "a space is not a chat"
    );

    let mut empty = old.clone();
    empty.ts_ms = 0;
    assert!(arrival_from(None, &empty).is_none(), "no message at all");
}

#[test]
fn a_moved_highlight_count_marks_the_arrival_a_mention() {
    let old = row("!pinned:beeper.local");
    let mut next = moved(&old);
    next.highlights = old.highlights + 1;
    let arrival = arrival_from(Some(&old), &next).expect("arrival");
    assert!(
        arrival.mention,
        "the server's highlight count is the mention"
    );
    assert!(arrival.chat_type == ChatType::Group);

    // A highlight that did not move is not a mention (an old unread mention).
    let stale = moved(&old);
    stale.highlights = old.highlights;
    assert!(!arrival_from(Some(&old), &stale).expect("arrival").mention);
}

#[test]
fn a_low_priority_and_a_muted_room_carry_their_flags() {
    let old = row("!low:beeper.local");
    let low = arrival_from(Some(&old), &moved(&old)).expect("arrival");
    assert!(low.low_priority);

    let old = row("!pinned:beeper.local");
    let mut next = moved(&old);
    next.muted = true;
    assert!(arrival_from(Some(&old), &next).expect("arrival").muted);
}

#[test]
fn an_undecryptable_newest_message_is_an_arrival_with_no_body() {
    let old = row("!plain:beeper.local");
    let mut next = moved(&old);
    next.preview = None;
    next.preview_utd = true;
    let arrival = arrival_from(Some(&old), &next).expect("arrival");
    assert!(arrival.utd);
    assert_eq!(arrival.body, None, "never the ciphertext");
}

#[test]
fn the_first_response_of_a_stream_and_a_stale_backlog_are_quiet() {
    let old = row("!plain:beeper.local");
    let fresh = arrival_from(Some(&old), &moved(&old)).expect("a new message");
    let live_at = fresh.ts_ms;

    // Normal: the message arrived after the stream went live.
    assert_eq!(
        live_arrivals(vec![fresh.clone()], false, live_at).len(),
        1,
        "a live message notifies"
    );

    // Startup, warm start, reconnect: the generation's first response is catch-up.
    assert!(
        live_arrivals(vec![fresh.clone()], true, live_at).is_empty(),
        "initial sync and catch-up are silent"
    );

    // A backlog split over several responses: its messages predate the stream.
    let mut stale = fresh.clone();
    stale.ts_ms = live_at - 5 * 60_000;
    assert!(
        live_arrivals(vec![stale], false, live_at).is_empty(),
        "backfill from before the stream went live is silent"
    );

    // Ordinary clock skew (a message timestamped 20 s before "now") still counts.
    let mut skewed = fresh;
    skewed.ts_ms = live_at - 20_000;
    assert_eq!(
        live_arrivals(vec![skewed], false, live_at).len(),
        1,
        "the slack absorbs skew without hiding a real message"
    );
}
