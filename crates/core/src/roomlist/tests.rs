//! The roomlist's fixture tests (booplet-8zm).

use super::avatars::pick_avatar;
use super::cache::CacheFile;
use super::preview::{apply_preview, preview_needs_fetch};
use super::*;

#[cfg(test)]
mod preview_retry_tests {
    use super::avatars::pick_avatar;
    use super::cache::CacheFile;
    use super::preview::{apply_preview, preview_needs_fetch};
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
    use super::avatars::pick_avatar;
    use super::cache::CacheFile;
    use super::preview::{apply_preview, preview_needs_fetch};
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
