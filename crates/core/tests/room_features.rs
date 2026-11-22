//! Parser tests over real-shaped `com.beeper.room_features` payloads.
//!
//! The fixtures are the JSON form of the bridges' `event.RoomFeatures` values,
//! copied from upstream `main` (2026-11-22) with the same fields and levels:
//!
//! * `gmessages_rcs.json` — `mautrix/gmessages` `pkg/connector/capabilities.go`,
//!   `rcsCaps` (RCS rejects MSC2530 captions: `file."m.image".caption = -2`);
//! * `gmessages_sms.json` — the same file's `smsCaps` (SMS/MMS accepts captions
//!   and has no `reply`, `edit`, `delete` or `typing_notifications`);
//! * `whatsapp.json` — `mautrix/whatsapp` `pkg/connector/capabilities.go`,
//!   `whatsappCaps` (formatting, edits with a 15-minute age, redactions with a
//!   two-day age).
//!
//! The schema is `mautrix/go` `event/capabilities.go`.

use booplet_core::features::RoomCapabilities;
use serde_json::Value;

fn fixture(name: &str) -> RoomCapabilities {
    let raw = match name {
        "gmessages_rcs" => include_str!("fixtures/room_features/gmessages_rcs.json"),
        "gmessages_sms" => include_str!("fixtures/room_features/gmessages_sms.json"),
        "whatsapp" => include_str!("fixtures/room_features/whatsapp.json"),
        other => panic!("unknown fixture {other}"),
    };
    let content: Value = serde_json::from_str(raw).expect("fixture is JSON");
    RoomCapabilities::from_features(&content)
}

#[test]
fn gmessages_rcs_offers_no_captions_and_no_edits() {
    let caps = fixture("gmessages_rcs");

    assert!(caps.text);
    assert!(caps.reply, "RCS supports replies");
    assert!(caps.react, "RCS supports reactions");
    assert!(caps.typing);
    assert!(!caps.edit, "rcsCaps advertises no edit");
    assert!(
        !caps.delete,
        "rcsCaps advertises no delete-for-everyone (delete_for_me is not a redaction)"
    );

    assert!(caps.files.image.send);
    assert!(
        !caps.files.image.caption,
        "RCS rejects captions: bridgev2 would answer ErrCaptionsNotAllowed"
    );
    assert!(!caps.files.video.caption);
    assert!(!caps.files.audio.caption);
    assert!(!caps.files.file.caption);
    assert!(caps.files.voice.send, "voices are an advertised type");
    assert!(!caps.files.voice.caption);
    assert!(caps.files.gif.send);
    assert!(!caps.files.gif.caption);
    assert!(!caps.files.sticker.send, "no m.sticker entry in rcsCaps");
    assert_eq!(caps.files.image.max_size, 100 * 1024 * 1024);

    assert!(!caps.formatting.any(), "rcsCaps advertises no formatting");
}

#[test]
fn gmessages_sms_accepts_captions_but_offers_no_replies_or_edits() {
    let caps = fixture("gmessages_sms");

    assert!(caps.text);
    assert!(!caps.reply, "smsCaps has no reply level");
    assert!(!caps.edit);
    assert!(!caps.delete);
    assert!(caps.react, "smsCaps advertises partial reactions");
    assert!(!caps.typing, "smsCaps has no typing_notifications");

    assert!(caps.files.image.send);
    assert!(
        caps.files.image.caption,
        "the same bridge accepts MSC2530 captions on SMS/MMS"
    );
    assert!(caps.files.file.caption);
    assert!(caps.files.voice.send);
    assert!(
        !caps.files.voice.caption,
        "smsCaps' voice entry has no caption field"
    );
}

#[test]
fn whatsapp_offers_every_ui_action_with_its_ages() {
    let caps = fixture("whatsapp");

    assert!(caps.text);
    assert!(caps.reply);
    assert!(caps.edit);
    assert!(caps.delete);
    assert!(caps.react);
    assert!(caps.typing);
    assert_eq!(caps.edit_max_age_secs, Some(15 * 60));
    assert_eq!(caps.delete_max_age_secs, Some(2 * 24 * 60 * 60));

    for (what, support) in [
        ("image", caps.files.image),
        ("video", caps.files.video),
        ("audio", caps.files.audio),
        ("file", caps.files.file),
        ("gif", caps.files.gif),
        ("sticker", caps.files.sticker),
        ("voice", caps.files.voice),
    ] {
        assert!(support.send, "{what} is advertised");
    }
    assert!(caps.files.image.caption);
    assert!(caps.files.image.max_caption_length == 65_536);
    assert!(
        !caps.files.audio.caption,
        "WhatsApp drops captions on m.audio (-1)"
    );
    assert!(!caps.files.voice.caption);
    assert!(!caps.files.sticker.caption);

    assert!(caps.formatting.bold);
    assert!(caps.formatting.code_block);
    assert!(caps.formatting.lists);
    assert!(caps.formatting.inline_link, "partial links are usable");
    assert!(!caps.formatting.underline, "not in whatsappCaps");
}

#[test]
fn a_native_room_offers_everything() {
    let caps = RoomCapabilities::default();
    assert!(caps.text && caps.reply && caps.edit && caps.delete && caps.react);
    assert!(caps.files.image.send && caps.files.image.caption);
    assert!(caps.files.voice.send && caps.files.voice.caption);
    assert!(caps.formatting.bold && caps.formatting.lists);
    assert_eq!(caps.edit_max_age_secs, None);
}
