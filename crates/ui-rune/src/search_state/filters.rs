//! The global search layer's filter chips (booplet-8zm).
//!
//! Network chip, DM/group kind and relative time window. The three choices are
//! stored as stable ids, so a file from an older build still opens on the same
//! filters.

use super::*;

/// What the global layer searches.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Scope {
    #[default]
    All,
    Chats,
    Messages,
}

impl Scope {
    pub const ALL: [Scope; 3] = [Scope::All, Scope::Chats, Scope::Messages];

    pub fn label(self) -> &'static str {
        match self {
            Scope::All => "All",
            Scope::Chats => "Chats",
            Scope::Messages => "Messages",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Scope::All => "all",
            Scope::Chats => "chats",
            Scope::Messages => "messages",
        }
    }
}

/// The DM/group filter (booplet-cup): a stored room kind, never a membership
/// guess, so a bridge room with two members still counts as a group.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ChatKind {
    #[default]
    Any,
    Dms,
    Groups,
}

impl ChatKind {
    pub const ALL: [ChatKind; 3] = [ChatKind::Any, ChatKind::Dms, ChatKind::Groups];

    pub fn label(self) -> &'static str {
        match self {
            ChatKind::Any => "Any chat",
            ChatKind::Dms => "DMs",
            ChatKind::Groups => "Groups",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            ChatKind::Any => "any",
            ChatKind::Dms => "dms",
            ChatKind::Groups => "groups",
        }
    }

    /// The saved form ([`ChatKind::id`]); an unknown value is "any".
    pub fn from_id(value: &str) -> ChatKind {
        match value {
            "dms" => ChatKind::Dms,
            "groups" => ChatKind::Groups,
            _ => ChatKind::Any,
        }
    }

    /// The index's `dm` bound: `Some(true)` DMs, `Some(false)` groups.
    pub fn dm(self) -> Option<bool> {
        match self {
            ChatKind::Any => None,
            ChatKind::Dms => Some(true),
            ChatKind::Groups => Some(false),
        }
    }

    pub fn matches(self, chat: &Chat) -> bool {
        match self {
            ChatKind::Any => true,
            ChatKind::Dms => chat.is_dm,
            ChatKind::Groups => !chat.is_dm,
        }
    }
}

/// The time window of the global search (booplet-cup). Anchored at the frame's
/// clock, so a frozen mock clock and a live wall clock take the same path.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum TimeRange {
    #[default]
    Any,
    Day,
    Week,
    Month,
    Year,
}

impl TimeRange {
    pub const ALL: [TimeRange; 5] = [
        TimeRange::Any,
        TimeRange::Day,
        TimeRange::Week,
        TimeRange::Month,
        TimeRange::Year,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TimeRange::Any => "Any time",
            TimeRange::Day => "Past day",
            TimeRange::Week => "Past week",
            TimeRange::Month => "Past month",
            TimeRange::Year => "Past year",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            TimeRange::Any => "any",
            TimeRange::Day => "day",
            TimeRange::Week => "week",
            TimeRange::Month => "month",
            TimeRange::Year => "year",
        }
    }

    /// The saved form ([`TimeRange::id`]); an unknown value is "any time".
    pub fn from_id(value: &str) -> TimeRange {
        match value {
            "day" => TimeRange::Day,
            "week" => TimeRange::Week,
            "month" => TimeRange::Month,
            "year" => TimeRange::Year,
            _ => TimeRange::Any,
        }
    }

    /// The inclusive lower bound in seconds, or `None` for "any time".
    pub fn since_secs(self, now: i64) -> Option<i64> {
        let days = match self {
            TimeRange::Any => return None,
            TimeRange::Day => 1,
            TimeRange::Week => 7,
            TimeRange::Month => 30,
            TimeRange::Year => 365,
        };
        Some(now.saturating_sub(days * 86_400))
    }
}
