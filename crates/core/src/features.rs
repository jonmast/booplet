//! `com.beeper.room_features` — Beeper's per-room capability advertisement.
//!
//! Bridges publish the event to tell clients which compose actions the remote
//! network supports (`reply`, `edit`, `reaction`, …) on a five-value scale:
//! `-2` rejected, `-1` dropped, `0` unsupported, `1` partial, `2` full. The
//! client must offer an action only when the level is `> 0`; an absent entry
//! means `0` for everything except file types (`-2`).
//!
//! This module exposes the capabilities the UI gates per room (text, replies,
//! edits, reactions). It is pure and works on the raw event content, so the
//! inbox cache and the app can reuse it without a network round-trip.

use matrix_sdk::Room;
use matrix_sdk::ruma::events::StateEventType;
use serde_json::Value;

/// The state event type bridges use to advertise room capabilities.
pub const ROOM_FEATURES_EVENT: &str = "com.beeper.room_features";

/// What the composer may offer for one room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoomCapabilities {
    /// Plain text messages (`m.text`).
    pub text: bool,
    /// Replying to a specific event (`m.in_reply_to` / rich reply fallback).
    pub reply: bool,
}

impl Default for RoomCapabilities {
    /// No `com.beeper.room_features` event: a native Matrix room, which accepts
    /// text and replies.
    fn default() -> Self {
        Self {
            text: true,
            reply: true,
        }
    }
}

impl RoomCapabilities {
    /// Parse the event *content*. A present event with an absent `reply` field
    /// means replies are unsupported (level 0), but text stays available unless
    /// a bridge explicitly advertises otherwise.
    pub fn from_features(content: &Value) -> Self {
        let reply = content
            .get("reply")
            .and_then(Value::as_i64)
            .is_some_and(|level| level > 0);
        // There is no `text` field in current bridgev2 builds; accept the
        // spellings a future bridge may use and treat absence as supported.
        let text = content
            .get("text")
            .or_else(|| content.get("send_text"))
            .or_else(|| content.get("message"))
            .and_then(Value::as_i64)
            .map(|level| level > 0)
            .unwrap_or(true);
        Self { text, reply }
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
                reply: true
            }
        );
    }

    #[test]
    fn reply_follows_the_support_level() {
        let full = RoomCapabilities::from_features(&json!({ "reply": 2 }));
        assert!(full.reply);

        let partial = RoomCapabilities::from_features(&json!({ "reply": 1 }));
        assert!(partial.reply);

        let unsupported = RoomCapabilities::from_features(&json!({ "reply": 0 }));
        assert!(!unsupported.reply);
        assert!(unsupported.text, "absent text stays supported");

        let rejected = RoomCapabilities::from_features(&json!({ "reply": -2 }));
        assert!(!rejected.reply);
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
        assert!(caps.text);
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
}
