//! `com.beeper.room_features` — Beeper's per-room capability advertisement.
//!
//! Bridges publish the event to tell clients which compose actions the remote
//! network supports on a five-value scale (`CapabilitySupportLevel` in
//! [`mautrix/go/event/capabilities.go`][caps]):
//!
//! | level | name | meaning |
//! |---|---|---|
//! | `-2` | rejected | the action is unsupported and the event would be rejected |
//! | `-1` | dropped | unsupported, no fallback: the event goes through but data is lost |
//! | `0` | unsupported | unsupported, but the bridge may have a fallback |
//! | `1` | partial | supported, possibly converted to another format |
//! | `2` | full | supported and safe to use |
//!
//! The client offers an action only when the level is `> 0` (partial counts as
//! supported: it is the bridge's conversion, not a loss). An absent top-level
//! entry means level `0`; an absent **file** entry means `-2`, because bridgev2
//! rejects a media type that has no [`FileFeatures`][file] entry at all
//! (`checkMessageContentCaps` in `bridgev2/portal.go`). A native Matrix room —
//! no `com.beeper.room_features` event — accepts everything, which is
//! [`RoomCapabilities::default`].
//!
//! The event content is the JSON form of `event.RoomFeatures`:
//! `formatting` (`FormattingFeatureMap`), `file` (`FileFeatureMap`, keyed by
//! Matrix msgtype plus `org.matrix.msc3245.voice`, `fi.mau.gif` and
//! `m.sticker`), `reply`, `edit`/`edit_max_count`/`edit_max_age`,
//! `delete`/`delete_max_age`, `reaction`, `typing_notifications` and the rest.
//! Fields this client does not offer (polls, threads, location, member actions,
//! state edits) are deliberately not modelled.
//!
//! This module is pure and works on the raw event content, so the inbox cache
//! and the app can reuse it without a network round-trip.
//!
//! [caps]: https://github.com/mautrix/go/blob/main/event/capabilities.go
//! [file]: https://github.com/mautrix/go/blob/main/event/capabilities.go

use matrix_sdk::Room;
use matrix_sdk::ruma::events::StateEventType;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The state event type bridges use to advertise room capabilities.
pub const ROOM_FEATURES_EVENT: &str = "com.beeper.room_features";

/// The level a top-level capability must reach to be offered: `1` (partial) or
/// `2` (full). `0` may have a bridge fallback but the action is not ours to
/// offer, and `-1`/`-2` lose or reject the event.
fn supported(level: Option<i64>) -> bool {
    level.is_some_and(|level| level > 0)
}

/// One top-level level from the event content (absent = `0`).
fn level(content: &Value, key: &str) -> Option<i64> {
    content.get(key).and_then(Value::as_i64)
}

/// A capability advertised as a JSON boolean (`typing_notifications`,
/// `read_receipts`). Absent = `false`, matching Go's zero value.
fn flag(content: &Value, key: &str) -> bool {
    content.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// Seconds from a `jsontime.Seconds` field (`edit_max_age`, `delete_max_age`).
fn seconds(content: &Value, key: &str) -> Option<u64> {
    let value = content.get(key)?;
    value
        .as_u64()
        .or_else(|| value.as_f64().map(|v| v.max(0.0) as u64))
}

/// Whether one media type may be sent, and how its caption is treated.
///
/// The schema has no per-type support level: a [`FileFeatures`][file] entry
/// means the type is accepted, and its `caption` level decides MSC2530
/// captions. An entry absent from the event's `file` map is rejected (`-2`).
///
/// [file]: https://github.com/mautrix/go/blob/main/event/capabilities.go
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileSupport {
    /// The bridge advertises this media type at all.
    pub send: bool,
    /// `file.<type>.caption > 0`: an MSC2530 caption (`body` = caption,
    /// `filename` = the file name) is delivered. When false the write path
    /// sends the picture and then the caption as its own `m.text` instead
    /// (booplet-doi).
    pub caption: bool,
    /// `file.<type>.max_size` in bytes; `0` means the bridge did not say.
    pub max_size: u64,
    /// `file.<type>.max_caption_length`; `0` means the bridge did not say.
    pub max_caption_length: usize,
}

impl Default for FileSupport {
    /// A native Matrix room: every media type and its caption are accepted.
    fn default() -> Self {
        Self {
            send: true,
            caption: true,
            max_size: 0,
            max_caption_length: 0,
        }
    }
}

impl FileSupport {
    /// One `file.<msgtype>` entry, or bridgev2's reject for a missing one.
    fn from_entry(entry: Option<&Value>) -> Self {
        let Some(entry) = entry.filter(|entry| entry.is_object()) else {
            return Self {
                send: false,
                caption: false,
                max_size: 0,
                max_caption_length: 0,
            };
        };
        Self {
            send: true,
            caption: supported(level(entry, "caption")),
            max_size: entry.get("max_size").and_then(Value::as_u64).unwrap_or(0),
            max_caption_length: entry
                .get("max_caption_length")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize,
        }
    }
}

/// The media capabilities the composer and the write path use.
///
/// `voice` is `org.matrix.msc3245.voice` and `gif` is `fi.mau.gif`, the two
/// pseudo-msgtypes in [`CapabilityMsgType`][caps]. Booplet sends voice notes as
/// plain `m.audio` today, so [`Self::voice`] is informational; the attach
/// menu's Voice item is gated by [`Self::audio`], which is the event that
/// actually leaves the client.
///
/// [caps]: https://github.com/mautrix/go/blob/main/event/capabilities.go
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileCapabilities {
    pub image: FileSupport,
    pub video: FileSupport,
    pub audio: FileSupport,
    pub file: FileSupport,
    pub voice: FileSupport,
    pub gif: FileSupport,
    pub sticker: FileSupport,
}

impl Default for FileCapabilities {
    fn default() -> Self {
        Self {
            image: FileSupport::default(),
            video: FileSupport::default(),
            audio: FileSupport::default(),
            file: FileSupport::default(),
            voice: FileSupport::default(),
            gif: FileSupport::default(),
            sticker: FileSupport::default(),
        }
    }
}

impl FileCapabilities {
    /// The support for the media event a `mime` would become. The client sends
    /// `m.image`/`m.video`/`m.audio` and falls back to `m.file`, exactly as
    /// matrix-sdk's attachment helper picks the msgtype.
    pub fn for_mime(&self, mime: &str) -> FileSupport {
        if mime.starts_with("image/") {
            self.image
        } else if mime.starts_with("video/") {
            self.video
        } else if mime.starts_with("audio/") {
            self.audio
        } else {
            self.file
        }
    }
}

/// The formatting subset a composer toolbar would offer.
///
/// Booplet's composer sends plain text and has no formatting toolbar today, so
/// nothing is greyed out from these flags yet. They are parsed and tested now
/// so the first toolbar reads one source of truth. A native room accepts all of
/// them (Matrix HTML).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FormattingCapabilities {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub inline_code: bool,
    pub code_block: bool,
    pub blockquote: bool,
    pub inline_link: bool,
    /// `user_link`: a `matrix.to` user pill in `formatted_body`. This is the
    /// mention capability: a bridge that does not list it (GMessages/SMS) reads
    /// only `body`, so a mention degrades to its display name there.
    pub user_link: bool,
    pub lists: bool,
    pub spoiler: bool,
}

impl Default for FormattingCapabilities {
    fn default() -> Self {
        Self {
            bold: true,
            italic: true,
            underline: true,
            strikethrough: true,
            inline_code: true,
            code_block: true,
            blockquote: true,
            inline_link: true,
            user_link: true,
            lists: true,
            spoiler: true,
        }
    }
}

impl FormattingCapabilities {
    fn from_map(map: Option<&Value>) -> Self {
        let Some(map) = map.filter(|map| map.is_object()) else {
            // The event has no formatting map: Go's zero map means "nothing".
            return Self {
                bold: false,
                italic: false,
                underline: false,
                strikethrough: false,
                inline_code: false,
                code_block: false,
                blockquote: false,
                inline_link: false,
                user_link: false,
                lists: false,
                spoiler: false,
            };
        };
        let listed = |key: &str| supported(level(map, key));
        Self {
            bold: listed("bold"),
            italic: listed("italic"),
            underline: listed("underline"),
            strikethrough: listed("strikethrough"),
            inline_code: listed("inline_code"),
            code_block: listed("code_block"),
            blockquote: listed("blockquote"),
            inline_link: listed("inline_link"),
            user_link: listed("user_link"),
            // The two list features travel separately; a composer needs both.
            lists: listed("unordered_list") && listed("ordered_list"),
            spoiler: listed("spoiler"),
        }
    }

    /// At least one formatting feature, i.e. a toolbar would have something to
    /// offer.
    pub fn any(self) -> bool {
        self.bold
            || self.italic
            || self.underline
            || self.strikethrough
            || self.inline_code
            || self.code_block
            || self.blockquote
            || self.inline_link
            || self.user_link
            || self.lists
            || self.spoiler
    }
}

/// What the UI may offer for one room.
///
/// Every flag answers "may this client send/offer the action to this
/// network?". It is a display gate: the write path re-reads the live event and
/// refuses independently, so a stale inbox row can never make an unsupported
/// write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoomCapabilities {
    /// Plain text messages (`m.text`). There is no `text` field in the
    /// bridgev2 schema; a future/experimental spelling is accepted and absence
    /// means supported.
    pub text: bool,
    /// Replying to a specific event (`m.in_reply_to` / rich reply fallback).
    pub reply: bool,
    /// Editing one of your own messages (`m.replace`).
    pub edit: bool,
    /// Redacting one of your own messages (delete for everyone).
    pub delete: bool,
    /// Adding and removing your own reactions (`m.reaction`).
    pub react: bool,
    /// `typing_notifications`: the network shows typing (a write gate too).
    pub typing: bool,
    /// `edit_max_age` in seconds: an older own message cannot be edited.
    pub edit_max_age_secs: Option<u64>,
    /// `edit_max_count`: how many times one message may be edited.
    pub edit_max_count: Option<usize>,
    /// `delete_max_age` in seconds: an older own message cannot be redacted.
    pub delete_max_age_secs: Option<u64>,
    /// Per-media-type sends and captions.
    pub files: FileCapabilities,
    /// Formatting features (no composer toolbar today).
    pub formatting: FormattingCapabilities,
}

impl Default for RoomCapabilities {
    /// No `com.beeper.room_features` event: a native Matrix room, which accepts
    /// every action this client offers.
    fn default() -> Self {
        Self {
            text: true,
            reply: true,
            edit: true,
            delete: true,
            react: true,
            typing: true,
            edit_max_age_secs: None,
            edit_max_count: None,
            delete_max_age_secs: None,
            files: FileCapabilities::default(),
            formatting: FormattingCapabilities::default(),
        }
    }
}

impl RoomCapabilities {
    /// Parse the event *content*.
    ///
    /// A present event with an absent `reply`/`edit`/`delete`/`reaction` field
    /// means level `0`, i.e. the bridge does not offer it. `text` is the
    /// exception (no schema field), and a missing `file` map means no media
    /// type is accepted.
    pub fn from_features(content: &Value) -> Self {
        // There is no `text` field in current bridgev2 builds; accept the
        // spellings a future bridge may use and treat absence as supported.
        let text = content
            .get("text")
            .or_else(|| content.get("send_text"))
            .or_else(|| content.get("message"))
            .and_then(Value::as_i64)
            .map(|level| level > 0)
            .unwrap_or(true);
        let file = content.get("file");
        let file_cap =
            |msgtype: &str| FileSupport::from_entry(file.and_then(|file| file.get(msgtype)));
        Self {
            text,
            reply: supported(level(content, "reply")),
            edit: supported(level(content, "edit")),
            delete: supported(level(content, "delete")),
            react: supported(level(content, "reaction")),
            typing: flag(content, "typing_notifications"),
            edit_max_age_secs: seconds(content, "edit_max_age"),
            edit_max_count: content
                .get("edit_max_count")
                .and_then(Value::as_u64)
                .map(|count| count as usize),
            delete_max_age_secs: seconds(content, "delete_max_age"),
            files: FileCapabilities {
                image: file_cap("m.image"),
                video: file_cap("m.video"),
                audio: file_cap("m.audio"),
                file: file_cap("m.file"),
                voice: file_cap("org.matrix.msc3245.voice"),
                gif: file_cap("fi.mau.gif"),
                sticker: file_cap("m.sticker"),
            },
            formatting: FormattingCapabilities::from_map(content.get("formatting")),
        }
    }
}

/// Read `com.beeper.room_features` from the local room state.
///
/// Returns [`RoomCapabilities::default`] when the event is absent (native
/// Matrix room), so callers never need a fallback of their own.
pub async fn room_capabilities(room: &Room) -> RoomCapabilities {
    let events = match room
        .get_state_events(StateEventType::from(ROOM_FEATURES_EVENT))
        .await
    {
        Ok(events) => events,
        Err(_) => return RoomCapabilities::default(),
    };
    for raw in events {
        if let Ok(value) = serde_json::to_value(&raw)
            && let Some(content) = value.get("content")
        {
            return RoomCapabilities::from_features(content);
        }
    }
    RoomCapabilities::default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn absent_event_means_native_room_defaults() {
        assert_eq!(
            RoomCapabilities::default(),
            RoomCapabilities {
                text: true,
                reply: true,
                edit: true,
                delete: true,
                react: true,
                typing: true,
                edit_max_age_secs: None,
                edit_max_count: None,
                delete_max_age_secs: None,
                files: FileCapabilities::default(),
                formatting: FormattingCapabilities::default(),
            }
        );
        assert!(RoomCapabilities::default().files.image.caption);
    }

    #[test]
    fn top_level_levels_follow_the_support_scale() {
        let full = RoomCapabilities::from_features(&json!({
            "reply": 2,
            "edit": 2,
            "delete": 2,
            "reaction": 2
        }));
        assert!(full.reply && full.edit && full.delete && full.react);

        let partial = RoomCapabilities::from_features(&json!({
            "reply": 1,
            "edit": 1,
            "delete": 1,
            "reaction": 1
        }));
        assert!(partial.reply && partial.edit && partial.delete && partial.react);

        // 0 may have a fallback, -1 loses data, -2 is rejected: offer none.
        for level in [0, -1, -2] {
            let caps = RoomCapabilities::from_features(&json!({
                "reply": level,
                "edit": level,
                "delete": level,
                "reaction": level
            }));
            assert!(!caps.reply, "reply {level}");
            assert!(!caps.edit, "edit {level}");
            assert!(!caps.delete, "delete {level}");
            assert!(!caps.react, "reaction {level}");
        }
    }

    #[test]
    fn absent_reply_key_in_a_features_event_disables_replies() {
        // Beeper's rule: absent means level 0, except for file entries.
        let caps = RoomCapabilities::from_features(&json!({
            "reaction": 2,
            "edit": 2,
            "formatting": {"bold": 2}
        }));
        assert!(!caps.reply);
        assert!(caps.text, "text has no schema field and stays supported");
        assert!(!caps.files.image.send, "no file map means no media");
    }

    #[test]
    fn an_explicit_text_level_can_disable_text() {
        assert!(!RoomCapabilities::from_features(&json!({ "text": 0 })).text);
        assert!(!RoomCapabilities::from_features(&json!({ "send_text": -1 })).text);
        assert!(RoomCapabilities::from_features(&json!({ "text": 1 })).text);
        // A real bridgev2 payload has no text field at all.
        assert!(
            RoomCapabilities::from_features(&json!({
                "max_text_length": 4096,
                "reply": 2,
                "reaction": 2
            }))
            .text
        );
    }

    #[test]
    fn file_entries_gate_the_type_and_its_caption() {
        let caps = RoomCapabilities::from_features(&json!({
            "file": {
                "m.image": {"caption": -2, "max_size": 1024},
                "m.audio": {"caption": -1},
                "m.file": {"caption": 0},
                "m.video": {"caption": 2},
            }
        }));
        assert!(caps.files.image.send);
        assert!(!caps.files.image.caption, "-2 rejects captions");
        assert_eq!(caps.files.image.max_size, 1024);
        assert!(caps.files.audio.send);
        assert!(!caps.files.audio.caption, "-1 drops captions");
        assert!(!caps.files.file.caption, "0 does not promise captions");
        assert!(caps.files.video.caption);
        // Absent type: bridgev2 rejects the message type outright.
        assert!(!caps.files.sticker.send);
        assert!(!caps.files.sticker.caption);
        // The pseudo-msgtypes are separate entries.
        assert!(!caps.files.voice.send);
        assert!(!caps.files.gif.send);
    }

    #[test]
    fn a_missing_caption_field_is_level_zero() {
        let caps = RoomCapabilities::from_features(&json!({
            "file": {"m.image": {"max_size": 2048}}
        }));
        assert!(caps.files.image.send);
        assert!(
            !caps.files.image.caption,
            "file.caption absent is level 0, not native-room true"
        );
    }

    #[test]
    fn mime_lookup_picks_the_msgtype_matrix_sdk_would() {
        let caps = RoomCapabilities::from_features(&json!({
            "file": {
                "m.image": {"caption": 2},
                "m.audio": {},
                "m.file": {}
            }
        }));
        assert!(caps.files.for_mime("image/png").caption);
        assert!(caps.files.for_mime("audio/ogg").send);
        assert!(caps.files.for_mime("text/plain").send);
        assert!(!caps.files.for_mime("video/mp4").send);
    }

    #[test]
    fn edit_and_delete_ages_are_parsed() {
        let caps = RoomCapabilities::from_features(&json!({
            "edit": 2,
            "edit_max_count": 5,
            "edit_max_age": 900,
            "delete": 2,
            "delete_max_age": 172800.0
        }));
        assert_eq!(caps.edit_max_age_secs, Some(900));
        assert_eq!(caps.edit_max_count, Some(5));
        assert_eq!(caps.delete_max_age_secs, Some(172_800));
    }

    #[test]
    fn typing_follows_the_boolean_flag() {
        assert!(
            RoomCapabilities::from_features(&json!({
                "typing_notifications": true
            }))
            .typing
        );
        assert!(!RoomCapabilities::from_features(&json!({ "reply": 2 })).typing);
    }

    #[test]
    fn formatting_lists_the_advertised_features() {
        let caps = RoomCapabilities::from_features(&json!({
            "formatting": {
                "bold": 2,
                "italic": 2,
                "strikethrough": 2,
                "inline_code": 2,
                "code_block": 1,
                "inline_link": 1,
                "unordered_list": 2,
                "ordered_list": 2
            }
        }));
        assert!(caps.formatting.bold);
        assert!(caps.formatting.code_block, "partial counts as supported");
        assert!(caps.formatting.lists);
        assert!(!caps.formatting.underline, "not advertised");
        assert!(!caps.formatting.spoiler);
        assert!(caps.formatting.any());
    }

    #[test]
    fn a_features_event_without_formatting_offers_none() {
        let caps = RoomCapabilities::from_features(&json!({ "reply": 2 }));
        assert!(!caps.formatting.any());
        assert!(!caps.formatting.bold);
    }
}
