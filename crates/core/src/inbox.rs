//! Beeper inbox semantics (pure functions, no Matrix client).
//!
//! Authoritative mapping:
//!   archive       room account data `com.beeper.inbox.done` (`updated_ts`/`at_order`)
//!   low priority  room tag `m.lowpriority`
//!   pin           room tag `m.favourite` (+ `order`)
//!   mute          room account data `com.beeper.mute` (`muted_until`)
//!   marked unread room account data `m.marked_unread` (`unread`, `ts`)
//!
//! Precedence (`EffectiveArchived`): marking a chat unread after archiving moves
//! it back to the inbox; clearing the unread flag keeps the timestamp, so the
//! chat does not jump back into the archive. The archive *view* also contains
//! low-priority chats.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const INBOX_DONE_EVENT: &str = "com.beeper.inbox.done";
pub const MARKED_UNREAD_EVENT: &str = "m.marked_unread";
pub const MUTE_EVENT: &str = "com.beeper.mute";
pub const TAG_EVENT: &str = "m.tag";

pub const TAG_FAVOURITE: &str = "m.favourite";
pub const TAG_LOW_PRIORITY: &str = "m.lowpriority";
pub const MUTED_FOREVER: i64 = -1;

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct InboxDoneContent {
    #[serde(default)]
    pub updated_ts: Option<i64>,
    #[serde(default)]
    pub at_order: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct MarkedUnreadContent {
    #[serde(default)]
    pub unread: bool,
    #[serde(default)]
    pub ts: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct MuteContent {
    #[serde(default)]
    pub muted_until: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct TagEventContent {
    #[serde(default)]
    pub tags: BTreeMap<String, TagInfo>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct TagInfo {
    #[serde(default)]
    pub order: Option<f64>,
}

/// Flattened tag facts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TagsFacts {
    pub favourite: bool,
    pub favourite_order: Option<f64>,
    pub low_priority: bool,
}

impl TagsFacts {
    pub fn from_content(content: &TagEventContent) -> Self {
        let favourite = content.tags.get(TAG_FAVOURITE);
        Self {
            favourite: favourite.is_some(),
            favourite_order: favourite.and_then(|t| t.order),
            low_priority: content.tags.contains_key(TAG_LOW_PRIORITY),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct InboxState {
    /// Effective archive state (Beeper's `EffectiveArchived`).
    pub archived: bool,
    /// The raw `com.beeper.inbox.done` flag, before marked-unread precedence.
    pub raw_archived: bool,
    pub archived_updated_ts: Option<i64>,
    pub low_priority: bool,
    /// Beeper's "Archive" view: archived OR low priority.
    pub in_archive_view: bool,
    pub pinned: bool,
    pub pin_order: Option<f64>,
    pub muted: bool,
    pub muted_until: Option<i64>,
    pub marked_unread: bool,
    pub marked_unread_ts: Option<i64>,
    pub unread_messages: u64,
    pub highlights: u64,
    pub is_unread: bool,
}

/// Compute Beeper's inbox state. `now_ms` is injectable for tests.
pub fn compute(
    done: Option<&InboxDoneContent>,
    marked: Option<&MarkedUnreadContent>,
    tags: &TagsFacts,
    mute: Option<&MuteContent>,
    unread_messages: u64,
    highlights: u64,
    now_ms: i64,
) -> InboxState {
    let archived_updated_ts = done.and_then(|d| d.updated_ts);
    let archived_at_order = done.and_then(|d| d.at_order);
    let raw_archived = archived_updated_ts.is_some() || archived_at_order.is_some();

    let marked_unread = marked.map(|m| m.unread).unwrap_or(false);
    let marked_unread_ts = marked.and_then(|m| m.ts).filter(|ts| *ts > 0);

    // Exact port of Beeper's EffectiveArchived:
    //   if MarkedUnreadUpdatedAt > 0:
    //     if ArchivedUpdatedTS != nil && ArchivedUpdatedTS < MarkedUnreadUpdatedAt: false
    //     if ArchivedUpdatedTS == nil && ArchivedAtOrder == nil: false
    //   return ArchivedUpdatedTS != nil || ArchivedAtOrder != nil
    let archived = if let Some(marked_ts) = marked_unread_ts {
        if let Some(done_ts) = archived_updated_ts
            && done_ts < marked_ts
        {
            false
        } else if archived_updated_ts.is_none() && archived_at_order.is_none() {
            false
        } else {
            archived_updated_ts.is_some() || archived_at_order.is_some()
        }
    } else {
        raw_archived
    };

    let muted_until = mute.and_then(|m| m.muted_until);
    let muted = muted_until.is_some_and(|until| until == MUTED_FOREVER || until > now_ms);

    InboxState {
        archived,
        raw_archived,
        archived_updated_ts,
        low_priority: tags.low_priority,
        in_archive_view: archived || tags.low_priority,
        pinned: tags.favourite,
        pin_order: tags.favourite_order,
        muted,
        muted_until,
        marked_unread,
        marked_unread_ts,
        unread_messages,
        highlights,
        is_unread: marked_unread || unread_messages > 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_800_000_000_000;

    fn done(v: serde_json::Value) -> Option<InboxDoneContent> {
        serde_json::from_value(v).ok()
    }
    fn marked(v: serde_json::Value) -> Option<MarkedUnreadContent> {
        serde_json::from_value(v).ok()
    }
    fn mute(v: serde_json::Value) -> Option<MuteContent> {
        serde_json::from_value(v).ok()
    }
    fn tags(v: serde_json::Value) -> TagsFacts {
        let content: TagEventContent = serde_json::from_value(v).unwrap();
        TagsFacts::from_content(&content)
    }

    #[test]
    fn archive_is_presence_of_done_fields() {
        let empty = done(json!({}));
        let s = compute(empty.as_ref(), None, &TagsFacts::default(), None, 0, 0, NOW);
        assert!(!s.archived && !s.raw_archived);

        let archived = done(json!({"updated_ts": 1700000000000i64, "at_order": 12}));
        let s = compute(
            archived.as_ref(),
            None,
            &TagsFacts::default(),
            None,
            0,
            0,
            NOW,
        );
        assert!(s.archived && s.raw_archived && s.in_archive_view);
    }

    #[test]
    fn marked_unread_after_archive_moves_to_inbox() {
        let archived = done(json!({"updated_ts": 1000}));
        let unread = marked(json!({"unread": true, "ts": 2000}));
        let s = compute(
            archived.as_ref(),
            unread.as_ref(),
            &TagsFacts::default(),
            None,
            0,
            0,
            NOW,
        );
        assert!(!s.archived);
        assert!(s.raw_archived);
        assert!(s.marked_unread && s.is_unread);
        assert!(!s.in_archive_view);
    }

    #[test]
    fn marked_unread_before_archive_does_not_unarchive() {
        let archived = done(json!({"updated_ts": 3000}));
        let unread = marked(json!({"unread": true, "ts": 2000}));
        let s = compute(
            archived.as_ref(),
            unread.as_ref(),
            &TagsFacts::default(),
            None,
            0,
            0,
            NOW,
        );
        assert!(s.archived);
        assert!(s.is_unread);
    }

    #[test]
    fn clearing_unread_keeps_timestamp_and_chat_out_of_archive() {
        // `ts` is retained when the unread flag is cleared. The archive timestamp
        // is older, so EffectiveArchived stays false (no jump back to archive).
        let archived = done(json!({"updated_ts": 1000}));
        let cleared = marked(json!({"unread": false, "ts": 2000}));
        let s = compute(
            archived.as_ref(),
            cleared.as_ref(),
            &TagsFacts::default(),
            None,
            0,
            0,
            NOW,
        );
        assert!(!s.archived);
        assert!(!s.marked_unread);
        assert!(!s.is_unread);
    }

    #[test]
    fn marked_unread_without_any_archive_is_inbox() {
        let unread = marked(json!({"unread": true, "ts": 2000}));
        let s = compute(
            None,
            unread.as_ref(),
            &TagsFacts::default(),
            None,
            0,
            0,
            NOW,
        );
        assert!(!s.archived && s.marked_unread);
    }

    #[test]
    fn low_priority_is_in_archive_view_but_not_archived() {
        let tags = tags(json!({"tags": {"m.lowpriority": {}}}));
        let s = compute(None, None, &tags, None, 0, 0, NOW);
        assert!(!s.archived);
        assert!(s.low_priority && s.in_archive_view);
    }

    #[test]
    fn pin_uses_favourite_tag_and_order() {
        let tags = tags(json!({"tags": {"m.favourite": {"order": 0.5}}}));
        let s = compute(None, None, &tags, None, 0, 0, NOW);
        assert!(s.pinned);
        assert_eq!(s.pin_order, Some(0.5));
        assert!(!s.archived && !s.in_archive_view);
    }

    #[test]
    fn mute_forever_timestamp_and_expiry() {
        let forever = mute(json!({"muted_until": -1}));
        let s = compute(
            None,
            None,
            &TagsFacts::default(),
            forever.as_ref(),
            0,
            0,
            NOW,
        );
        assert!(s.muted);

        let future = mute(json!({"muted_until": NOW + 60_000}));
        let s = compute(
            None,
            None,
            &TagsFacts::default(),
            future.as_ref(),
            0,
            0,
            NOW,
        );
        assert!(s.muted);

        let past = mute(json!({"muted_until": NOW - 1}));
        let s = compute(None, None, &TagsFacts::default(), past.as_ref(), 0, 0, NOW);
        assert!(!s.muted);

        let zero = mute(json!({"muted_until": 0}));
        let s = compute(None, None, &TagsFacts::default(), zero.as_ref(), 0, 0, NOW);
        assert!(!s.muted);
    }

    #[test]
    fn unread_counts_make_rooms_unread() {
        let s = compute(None, None, &TagsFacts::default(), None, 4, 1, NOW);
        assert!(s.is_unread);
        assert_eq!(s.unread_messages, 4);
        assert_eq!(s.highlights, 1);
    }
}
