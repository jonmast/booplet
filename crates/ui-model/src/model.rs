//! Plain data for an inbox row and a timeline row.
//!
//! These are the shapes a view reads. They intentionally mirror the GTK app's
//! `ChatData`/`MsgData` fields (so the port can be compared side by side) while
//! staying free of GObject or Rune types.

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Network
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Serialize, Deserialize)]
pub enum Network {
    IMessage,
    Sms,
    WhatsApp,
    Signal,
    Telegram,
    Discord,
    /// A bridged network outside the six first-class ones (Slack, Instagram…).
    Other,
}

impl Network {
    pub const ALL: [Network; 6] = [
        Network::IMessage,
        Network::Sms,
        Network::WhatsApp,
        Network::Signal,
        Network::Telegram,
        Network::Discord,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Network::IMessage => "iMessage",
            Network::Sms => "SMS",
            Network::WhatsApp => "WhatsApp",
            Network::Signal => "Signal",
            Network::Telegram => "Telegram",
            Network::Discord => "Discord",
            Network::Other => "Other",
        }
    }

    /// The one-letter glyph drawn in the avatar badge.
    pub fn badge(self) -> &'static str {
        match self {
            Network::IMessage => "i",
            Network::Sms => "S",
            Network::WhatsApp => "W",
            Network::Signal => "S",
            Network::Telegram => "T",
            Network::Discord => "D",
            Network::Other => "·",
        }
    }

    /// Palette slot for the badge; the UI owns the actual colours.
    pub fn accent_slot(self) -> usize {
        match self {
            Network::IMessage => 0,
            Network::Sms => 3,
            Network::WhatsApp => 4,
            Network::Signal => 2,
            Network::Telegram => 1,
            Network::Discord => 5,
            Network::Other => 6,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Network::IMessage => "imessage",
            Network::Sms => "sms",
            Network::WhatsApp => "whatsapp",
            Network::Signal => "signal",
            Network::Telegram => "telegram",
            Network::Discord => "discord",
            Network::Other => "other",
        }
    }

    /// Map a normalised bridge network id from core (`whatsapp`, `gmessages`,
    /// `imessage`, …) onto a badge.
    pub fn from_bridge_id(id: &str) -> Network {
        match id {
            "imessage" | "imessagego" => Network::IMessage,
            "sms" | "gmessages" | "gvoice" => Network::Sms,
            "whatsapp" => Network::WhatsApp,
            "signal" => Network::Signal,
            "telegram" => Network::Telegram,
            "discord" | "discordgo" => Network::Discord,
            _ => Network::Other,
        }
    }

    pub fn from_row(network: Option<&str>) -> Network {
        network.map(Network::from_bridge_id).unwrap_or(Network::Other)
    }

    /// Slack/Discord have no read receipts; iMessage is unreliable.
    pub fn reads_receipts(self) -> bool {
        !matches!(self, Network::Discord | Network::Other)
    }

    pub fn supports_reactions(self) -> bool {
        self != Network::Sms
    }
}

// ---------------------------------------------------------------------------
// Inbox row
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Chat {
    pub id: String,
    pub name: String,
    pub network: Network,
    pub is_dm: bool,
    pub members: u32,
    pub member_names: Vec<String>,
    /// Stable hash for the avatar gradient.
    pub avatar_seed: u64,
    /// Seconds since the epoch of the newest *real* message (0 = none).
    pub ts: i64,
    pub unread: u32,
    pub mention: bool,
    pub muted: bool,
    pub pinned: bool,
    pub archived: bool,
    pub draft: bool,
    /// Already formatted for the row (`You: …`, `Sheila: …`, DM without prefix).
    pub preview: String,
    pub tick: Tick,
    /// `com.beeper.room_features` — the composer greys out when false.
    pub can_send_text: bool,
    pub can_reply: bool,
}

impl Chat {
    /// The default row for a chat id; tests and the live adapter fill the rest.
    pub fn empty(id: impl Into<String>, name: impl Into<String>, network: Network) -> Chat {
        Chat {
            id: id.into(),
            name: name.into(),
            network,
            is_dm: true,
            members: 2,
            member_names: Vec::new(),
            avatar_seed: 0,
            ts: 0,
            unread: 0,
            mention: false,
            muted: false,
            pinned: false,
            archived: false,
            draft: false,
            preview: String::new(),
            tick: Tick::None,
            can_send_text: true,
            can_reply: true,
        }
    }
}

// ---------------------------------------------------------------------------
// Timeline row
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tick {
    #[default]
    None,
    Sent,
    Delivered,
    Read,
    Failed,
}

impl Tick {
    /// 0 none, 1 sent, 2 delivered, 3 read, 4 failed: what the tick transition
    /// keys on.
    pub fn stage(self) -> u8 {
        match self {
            Tick::None => 0,
            Tick::Sent => 1,
            Tick::Delivered => 2,
            Tick::Read => 3,
            Tick::Failed => 4,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Media {
    #[default]
    None,
    Image,
    Video,
    Voice,
    Sticker,
    File,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ReplyRef {
    pub sender: String,
    pub excerpt: String,
    /// Event id of the replied-to message when the backend knows it.
    pub event_id: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Reaction {
    pub emoji: String,
    pub count: u32,
    pub mine: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Msg {
    pub id: String,
    pub sender: String,
    /// Raw Matrix user id when known (avatar/member lookups); never drawn.
    pub sender_id: Option<String>,
    pub body: String,
    pub mine: bool,
    /// Seconds since the epoch.
    pub ts: i64,
    /// Local day number (`ts.div_euclid(86_400)`), for the day dividers.
    pub day: i64,
    /// A membership/state notice drawn centred, not as a bubble.
    pub notice: bool,
    pub media: Media,
    /// Index into the UI's procedural photo set (mock) — `None` for live rows
    /// until the media package fetches a real texture.
    pub photo: Option<usize>,
    pub reply: Option<ReplyRef>,
    pub reactions: Vec<Reaction>,
    pub tick: Tick,
    /// Arrived while the window was open: the row enters with presence motion.
    pub fresh: bool,
    pub edited: bool,
    pub redacted: bool,
}

impl Msg {
    pub fn new(
        id: impl Into<String>,
        sender: impl Into<String>,
        body: impl Into<String>,
        mine: bool,
        ts: i64,
    ) -> Msg {
        let ts = ts;
        Msg {
            id: id.into(),
            sender: sender.into(),
            sender_id: None,
            body: body.into(),
            mine,
            ts,
            day: ts.div_euclid(86_400),
            notice: false,
            media: Media::None,
            photo: None,
            reply: None,
            reactions: Vec::new(),
            tick: Tick::None,
            fresh: false,
            edited: false,
            redacted: false,
        }
    }
}

// ---------------------------------------------------------------------------
// Accounts
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AccountState {
    Connected,
    Connecting,
    LoggedOut,
    Disconnected,
    Unknown,
}

impl AccountState {
    pub fn label(self) -> &'static str {
        match self {
            AccountState::Connected => "Connected",
            AccountState::Connecting => "Connecting",
            AccountState::LoggedOut => "Logged out",
            AccountState::Disconnected => "Disconnected",
            AccountState::Unknown => "Unknown",
        }
    }

    pub fn from_bridge(state: &str) -> AccountState {
        match state.to_ascii_lowercase().as_str() {
            "connected" | "running" | "ok" | "healthy" => AccountState::Connected,
            "connecting" | "starting" | "syncing" => AccountState::Connecting,
            "logged_out" | "logged-out" | "loggedout" => AccountState::LoggedOut,
            "disconnected" | "offline" | "down" | "error" | "broken" => AccountState::Disconnected,
            _ => AccountState::Unknown,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Account {
    pub network: Network,
    pub display_name: String,
    pub state: AccountState,
    pub bridge_id: String,
    pub login_id: Option<String>,
    pub username: Option<String>,
    pub message: Option<String>,
}

// ---------------------------------------------------------------------------
// Inbox filters
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InboxFilter {
    All,
    Unread,
    Dms,
    Groups,
    Pinned,
    Archived,
    Network(Network),
}

impl InboxFilter {
    pub const BAR: [InboxFilter; 5] = [
        InboxFilter::All,
        InboxFilter::Unread,
        InboxFilter::Dms,
        InboxFilter::Groups,
        InboxFilter::Pinned,
    ];

    pub fn label(self) -> String {
        match self {
            InboxFilter::All => "All".into(),
            InboxFilter::Unread => "Unread".into(),
            InboxFilter::Dms => "DMs".into(),
            InboxFilter::Groups => "Groups".into(),
            InboxFilter::Pinned => "Pinned".into(),
            InboxFilter::Archived => "Archived".into(),
            InboxFilter::Network(n) => n.label().into(),
        }
    }

    pub fn matches(self, chat: &Chat) -> bool {
        match self {
            InboxFilter::All => !chat.archived,
            InboxFilter::Unread => !chat.archived && chat.unread > 0,
            InboxFilter::Dms => !chat.archived && chat.is_dm,
            InboxFilter::Groups => !chat.archived && !chat.is_dm,
            InboxFilter::Pinned => chat.pinned,
            InboxFilter::Archived => chat.archived,
            InboxFilter::Network(n) => !chat.archived && chat.network == n,
        }
    }
}

/// Beeper's inbox order: pinned first, then newest real message.
pub fn inbox_order(a: &Chat, b: &Chat) -> std::cmp::Ordering {
    b.pinned
        .cmp(&a.pinned)
        .then_with(|| b.ts.cmp(&a.ts))
        .then_with(|| a.id.cmp(&b.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_ids_map_to_the_six_badges() {
        assert_eq!(Network::from_bridge_id("whatsapp"), Network::WhatsApp);
        assert_eq!(Network::from_bridge_id("gmessages"), Network::Sms);
        assert_eq!(Network::from_bridge_id("imessage"), Network::IMessage);
        assert_eq!(Network::from_bridge_id("slack"), Network::Other);
    }

    #[test]
    fn filters_respect_archive_and_pin() {
        let mut chat = Chat::empty("c", "Maya", Network::WhatsApp);
        chat.unread = 2;
        assert!(InboxFilter::Unread.matches(&chat));
        chat.archived = true;
        assert!(!InboxFilter::Unread.matches(&chat));
        assert!(InboxFilter::Archived.matches(&chat));
        chat.archived = false;
        chat.pinned = true;
        assert!(InboxFilter::Pinned.matches(&chat));
    }

    #[test]
    fn pin_wins_over_recency() {
        let mut old = Chat::empty("a", "Old", Network::Sms);
        old.pinned = true;
        old.ts = 10;
        let mut new = Chat::empty("b", "New", Network::Sms);
        new.ts = 99;
        let mut rows = vec![new, old];
        rows.sort_by(inbox_order);
        assert_eq!(rows[0].id, "a");
    }
}
