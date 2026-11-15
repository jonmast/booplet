//! Classic-sync room-list diffs, ordering and preview extraction.
//!
//! The preview tests use raw event JSON (no Matrix client); the model tests use
//! `tests/fixtures/roomlist/rows.json` so classification/serialisation changes
//! are caught.

use beeper_lite_core::roomlist::{
    RoomDiff, RoomListModel, RoomRow, message_preview_from_json, network_counts,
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
}
