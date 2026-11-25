//! Chat avatar and display-name resolution for inbox rows (booplet-8zm).

use matrix_sdk::Room;

use super::*;
use crate::classify::RoomFacts;
use crate::util::looks_like_service_user;

/// A cached row has a preview sender id but no resolved display name.
pub(super) fn needs_sender_resolution(row: &RoomRow) -> bool {
    !row.preview_own
        && row.chat_type != ChatType::Dm
        && row.preview_sender.is_none()
        && row.preview_sender_id.is_some()
        && row.has_preview()
}

/// A chat avatar: a plain `mxc://` URI or an encrypted `avatar_file`.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct AvatarPick {
    pub(super) mxc: String,
    /// Verbatim `EncryptedFileInfo` when the avatar is encrypted.
    pub(super) file: Option<serde_json::Value>,
}

/// Choose the avatar described by an `avatar_url` / `avatar_file` pair.
///
/// An `avatar_file` wins over a plain `avatar_url`: when both are present the
/// URL is the same blob and only the file carries the key, so fetching the URL
/// alone would paint ciphertext. A file without its own `url` falls back to the
/// sibling URL (the `file` + `url` shape `m.room.avatar` uses).
pub(super) fn pick_avatar(
    url: Option<&str>,
    file: Option<&serde_json::Value>,
) -> Option<AvatarPick> {
    let non_empty = |value: &str| !value.trim().is_empty();
    if let Some(file) = file.filter(|file| file.is_object()) {
        let file_url = file.get("url").and_then(|url| url.as_str());
        if let Some(mxc) = file_url.or(url).filter(|mxc| non_empty(mxc)) {
            return Some(AvatarPick {
                mxc: mxc.to_owned(),
                file: Some(file.clone()),
            });
        }
    }
    url.filter(|url| non_empty(url)).map(|mxc| AvatarPick {
        mxc: mxc.to_owned(),
        file: None,
    })
}

/// The room's avatar, including an encrypted `m.room.avatar` `file` /
/// `avatar_file` that the typed SDK accessor drops. Falls back to the cached
/// plain URI when the state read yields nothing.
pub(super) async fn room_avatar(room: &Room) -> Option<AvatarPick> {
    use matrix_sdk::ruma::events::StateEventType;

    if let Ok(events) = room.get_state_events(StateEventType::RoomAvatar).await {
        for raw in events {
            let Ok(value) = serde_json::to_value(&raw) else {
                continue;
            };
            let Some(content) = value.get("content") else {
                continue;
            };
            let pick = pick_avatar(
                content.get("url").and_then(|url| url.as_str()),
                content.get("avatar_file").or_else(|| content.get("file")),
            );
            if pick.is_some() {
                return pick;
            }
        }
    }
    room.avatar_url().map(|url| AvatarPick {
        mxc: url.to_string(),
        file: None,
    })
}

pub(super) fn bridge_avatar(facts: &RoomFacts) -> Option<AvatarPick> {
    let channel = facts.bridge.as_ref().and_then(|b| b.channel.as_ref())?;
    pick_avatar(channel.avatar_url.as_deref(), channel.avatar_file.as_ref())
}

/// Beeper's canonical name: bridge remote name, then `m.room.name`, then a
/// human member for DMs where Matrix would render "X and N others".
pub(super) fn display_name(facts: &RoomFacts, room: &Room) -> String {
    let bridge_name = facts
        .bridge
        .as_ref()
        .and_then(|b| b.channel.as_ref())
        .and_then(|c| c.displayname.clone())
        .filter(|name| !name.trim().is_empty());
    let mut name = bridge_name
        .or_else(|| facts.name.clone())
        .or_else(|| room.cached_display_name().map(|n| n.to_string()));
    if name.as_deref().is_none_or(|n| n.ends_with("others"))
        && let Some(member_name) = facts
            .members
            .iter()
            .filter(|m| !m.is_self && !looks_like_service_user(&m.user_id))
            .find_map(|m| m.display_name.clone())
    {
        name = Some(member_name);
    }
    name.filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| facts.room_id.clone())
}

// ---------------------------------------------------------------------------
// Small helpers for callers
// ---------------------------------------------------------------------------

impl RoomDiff {
    /// Number of rows in this diff (for logs/tests).
    pub fn len(&self) -> usize {
        match self {
            RoomDiff::Reset(rows) => rows.len(),
            RoomDiff::Added(_) | RoomDiff::Updated(_) | RoomDiff::Removed { .. } => 1,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
