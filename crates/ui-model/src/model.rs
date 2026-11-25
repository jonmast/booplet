//! Plain data for an inbox row and a timeline row.
//!
//! These are the shapes a view reads. They mirror the retired GTK app's
//! `ChatData`/`MsgData` fields (so the port could be compared side by side)
//! while staying free of GObject or Rune types.

use booplet_core::features::RoomCapabilities;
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

    /// The short glyph drawn in the avatar badge and the rail's network dot.
    ///
    /// Every network gets its own string: SMS and Signal both used to read "S",
    /// which made the rail's dots indistinguishable at a glance. Two- and
    /// three-letter forms are set a little smaller by the UI
    /// (`view::widgets::badge_pt`), so they still fit the 15 pt avatar badge.
    pub fn badge(self) -> &'static str {
        match self {
            Network::IMessage => "i",
            Network::Sms => "SMS",
            Network::WhatsApp => "WA",
            Network::Signal => "SIG",
            Network::Telegram => "TG",
            Network::Discord => "DC",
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

    /// The inverse of [`Network::id`], for a stored preference. `None` for an
    /// id this build does not know, so a file from a newer build narrows nothing.
    pub fn from_id(id: &str) -> Option<Network> {
        [
            Network::IMessage,
            Network::Sms,
            Network::WhatsApp,
            Network::Signal,
            Network::Telegram,
            Network::Discord,
            Network::Other,
        ]
        .into_iter()
        .find(|network| network.id() == id)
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
        network
            .map(Network::from_bridge_id)
            .unwrap_or(Network::Other)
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

#[derive(Clone, PartialEq, Debug)]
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
    /// The `m.favourite` tag's `order` (0..1), or `None` for a pin without one.
    /// The favourites strip sorts by this; the spec puts an unordered pin after
    /// every ordered one, so `None` compares as `1.0` (Beeper's clients do the
    /// same when they sort pins).
    pub favourite_order: Option<f64>,
    pub archived: bool,
    pub draft: bool,
    /// Already formatted for the row (`You: …`, `Sheila: …`, DM without prefix).
    pub preview: String,
    pub tick: Tick,
    /// `com.beeper.room_features`: which actions this room's network offers.
    /// The composer, menus and attach picker grey out the rest; a native room
    /// (no event) allows everything.
    pub caps: RoomCapabilities,
}

impl Chat {
    /// The chat type core's preview rules need.
    pub fn chat_type(&self) -> booplet_core::classify::ChatType {
        if self.is_dm {
            booplet_core::classify::ChatType::Dm
        } else {
            booplet_core::classify::ChatType::Group
        }
    }

    /// Beeper's one-line inbox preview.
    ///
    /// Backends format `preview` with `booplet_core::roomlist::preview_line`
    /// (the same rules as `RoomRow::preview_line`): own messages carry `You:`,
    /// 1:1 DMs carry no sender prefix, groups carry `Sender:`, and a sender that
    /// cannot be resolved is the neutral `Someone`. The inbox only adds the
    /// draft prefix, because a draft is local UI state rather than a room event.
    pub fn preview_line(&self) -> String {
        if self.draft && !self.preview.starts_with("Draft: ") {
            format!("Draft: {}", self.preview)
        } else {
            self.preview.clone()
        }
    }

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
            favourite_order: None,
            archived: false,
            draft: false,
            preview: String::new(),
            tick: Tick::None,
            caps: RoomCapabilities::default(),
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
    /// Queued or in flight: a local echo the homeserver has not acknowledged
    /// yet. Both paths show it (the mock's own echo and matrix-sdk's live one),
    /// so the timeline draws a pending clock instead of claiming a send.
    Sending,
    Sent,
    Delivered,
    Read,
    Failed,
}

impl Tick {
    /// 0 none, 1 sending, 2 sent, 3 delivered, 4 read, 5 failed: the order the
    /// mock's tick walk compares (and the key a tick glyph transitions on).
    pub fn stage(self) -> u8 {
        match self {
            Tick::None => 0,
            Tick::Sending => 1,
            Tick::Sent => 2,
            Tick::Delivered => 3,
            Tick::Read => 4,
            Tick::Failed => 5,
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

// ---------------------------------------------------------------------------
// Media and link previews
// ---------------------------------------------------------------------------

/// An encrypted media blob, kept as the verbatim `EncryptedFile` JSON so the
/// media layer can decrypt it with matrix-sdk without this crate depending on
/// Matrix types.
#[derive(Clone, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub struct EncryptedFile {
    pub json: serde_json::Value,
}

/// A chat or sender avatar: a plain `mxc://` URI or an encrypted
/// `avatar_file` (`EncryptedFileInfo`, whose own `url` carries the mxc).
///
/// Kept as one value so the mxc and its key cannot drift apart: the media
/// layer needs both, and the texture cache keys on the mxc either way.
#[derive(Clone, PartialEq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Avatar {
    #[serde(default)]
    pub mxc: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypted: Option<EncryptedFile>,
}

impl Avatar {
    /// A plain, unencrypted avatar.
    pub fn plain(mxc: impl Into<String>) -> Avatar {
        Avatar {
            mxc: mxc.into(),
            encrypted: None,
        }
    }

    /// An encrypted avatar with its verbatim `avatar_file` JSON.
    pub fn encrypted(mxc: impl Into<String>, json: serde_json::Value) -> Avatar {
        Avatar {
            mxc: mxc.into(),
            encrypted: Some(EncryptedFile { json }),
        }
    }

    /// The wire shape `{"avatar_url": …, "avatar_file": {…}}`: an encrypted
    /// file wins over its sibling URL (the URL is the same blob, and only the
    /// file has the key). A file without a `url` borrows the sibling URL.
    pub fn from_fields(url: Option<&str>, file: Option<&serde_json::Value>) -> Option<Avatar> {
        let non_empty = |value: &str| !value.trim().is_empty();
        if let Some(file) = file.filter(|file| file.is_object()) {
            let file_url = file.get("url").and_then(|url| url.as_str());
            if let Some(mxc) = file_url.or(url).filter(|mxc| non_empty(mxc)) {
                return Some(Avatar::encrypted(mxc, file.clone()));
            }
        }
        url.filter(|url| non_empty(url)).map(Avatar::plain)
    }

    pub fn is_empty(&self) -> bool {
        self.mxc.trim().is_empty()
    }

    /// A square-crop media request for this avatar.
    pub fn spec(&self) -> MediaSpec {
        let mut spec = MediaSpec::avatar(self.mxc.clone());
        spec.encrypted = self.encrypted.clone();
        spec
    }
}

impl From<&str> for Avatar {
    fn from(mxc: &str) -> Avatar {
        Avatar::plain(mxc)
    }
}

impl From<String> for Avatar {
    fn from(mxc: String) -> Avatar {
        Avatar::plain(mxc)
    }
}

/// A smaller copy of a media blob (an encrypted `thumbnail_file`, a link
/// preview's `og:image`), so a bubble can paint something before the full file
/// arrives.
#[derive(Clone, PartialEq, Debug)]
pub struct MediaThumb {
    pub mxc: String,
    pub encrypted: Option<EncryptedFile>,
    pub width: u32,
    pub height: u32,
}

/// Everything a UI needs to request one media blob at a display size.
///
/// The backend owns the fetch (it holds the Matrix client and the media cache);
/// the UI owns the texture cache and keys it by [`MediaSpec::cache_key`]. This
/// is plain data on purpose: a fixture test can build one without a session.
#[derive(Clone, PartialEq, Debug)]
pub struct MediaSpec {
    pub mxc: String,
    /// Set when the blob is encrypted (`file` / `thumbnail_file`).
    pub encrypted: Option<EncryptedFile>,
    pub kind: Media,
    /// Height / width, clamped to `0.2..=2.5`. The bubble and viewer use it to
    /// reserve space before the bytes arrive.
    pub aspect: f32,
    pub width: u32,
    pub height: u32,
    /// Voice/video length in milliseconds, when the event carries one.
    pub duration_ms: Option<u64>,
    /// `info.blurhash`: a tiny placeholder while loading.
    pub blurhash: Option<String>,
    pub mimetype: Option<String>,
    pub size: Option<u64>,
    /// A square crop for an avatar rather than a timeline attachment.
    pub avatar: bool,
    /// `info.thumbnail_url` / `info.thumbnail_file`, when present.
    pub thumbnail: Option<MediaThumb>,
}

impl MediaSpec {
    /// An avatar request: square crop, no attachment metadata.
    pub fn avatar(mxc: impl Into<String>) -> MediaSpec {
        MediaSpec {
            mxc: mxc.into(),
            encrypted: None,
            kind: Media::Image,
            aspect: 1.0,
            width: 0,
            height: 0,
            duration_ms: None,
            blurhash: None,
            mimetype: None,
            size: None,
            avatar: true,
            thumbnail: None,
        }
    }

    pub fn is_encrypted(&self) -> bool {
        self.encrypted.is_some()
    }

    /// Stable texture-cache key. The display size is part of the key: an avatar
    /// mounted at 32 px and the same mxc in the lightbox are different textures.
    pub fn cache_key(&self, px: u32) -> String {
        let role = if self.avatar { "avatar" } else { "media" };
        format!("{role}:{}:{}", self.mxc, px.max(1))
    }
}

/// A link preview the bridge already fetched (`com.beeper.linkpreviews`). The
/// client renders it and never runs its own URL previewer.
#[derive(Clone, PartialEq, Debug)]
pub struct LinkPreview {
    pub title: String,
    pub domain: String,
    pub description: String,
    /// The canonical URL the card opens.
    pub url: String,
    /// `og:image`, when it is an mxc URI the media layer can fetch.
    pub image: Option<MediaSpec>,
    /// Stable hash for the card's placeholder gradient.
    pub seed: u64,
}

impl LinkPreview {
    pub fn has_image(&self) -> bool {
        self.image.is_some()
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Reaction {
    pub emoji: String,
    pub count: u32,
    pub mine: bool,
    /// Who reacted, by display name in the order the source listed them ("You"
    /// for this account). The live mapper resolves member ids; mock fixtures
    /// carry a deterministic cast. Empty means "unknown" (an older fixture), and
    /// the view falls back to its roster rather than inventing nobody.
    pub senders: Vec<String>,
}

impl Reaction {
    /// A reaction with no sender names: the count is all that is known.
    pub fn new(emoji: impl Into<String>, count: u32, mine: bool) -> Reaction {
        Reaction {
            emoji: emoji.into(),
            count,
            mine,
            senders: Vec::new(),
        }
    }
}

/// One mention inside a message body: the byte range of the display name and
/// the Matrix user it points at. `mine` is true when the range names this
/// account, which the timeline draws as a highlight.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Mention {
    pub start: usize,
    pub end: usize,
    pub user_id: String,
    pub mine: bool,
}

/// A room participant the composer's `@` picker can name.
///
/// The id is the Matrix user id (`@localpart:server`); the picker also matches
/// the localpart. `avatar` is the member's own profile picture when the backend
/// knows one.
#[derive(Clone, PartialEq, Debug)]
pub struct Member {
    pub user_id: String,
    pub name: String,
    pub avatar: Option<Avatar>,
    /// This account itself. The member store lists every joined member (the
    /// info panel shows the whole roster); the `@` picker filters this one out,
    /// because you cannot mention yourself.
    pub is_me: bool,
}

impl Member {
    pub fn new(user_id: impl Into<String>, name: impl Into<String>) -> Member {
        Member {
            user_id: user_id.into(),
            name: name.into(),
            avatar: None,
            is_me: false,
        }
    }

    /// This account itself, for the info panel's roster.
    pub fn me(user_id: impl Into<String>, name: impl Into<String>) -> Member {
        Member {
            is_me: true,
            ..Member::new(user_id, name)
        }
    }

    /// The part before the server (`alice` in `@alice:example.org`), for
    /// matching what the user typed.
    pub fn localpart(&self) -> &str {
        let id = self.user_id.strip_prefix('@').unwrap_or(&self.user_id);
        id.split(':').next().unwrap_or(id)
    }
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
    /// Index into the UI's procedural photo set (mock) — `None` for live rows,
    /// which carry a [`MediaSpec`] instead.
    pub photo: Option<usize>,
    /// The live media blob for this row (encrypted files, thumbnails, aspect,
    /// blurhash, duration). `None` for mock rows and plain text.
    pub media_spec: Option<MediaSpec>,
    pub reply: Option<ReplyRef>,
    pub reactions: Vec<Reaction>,
    /// User mentions recovered from `formatted_body` (`matrix.to` pills). The
    /// timeline draws each range as a pill and `mine` ones highlighted.
    pub mentions: Vec<Mention>,
    /// The bridge's bundled preview (`com.beeper.linkpreviews`).
    pub link_preview: Option<LinkPreview>,
    pub tick: Tick,
    /// Arrived while the window was open: the row enters with presence motion.
    pub fresh: bool,
    pub edited: bool,
    pub redacted: bool,
    /// Encrypted event we cannot read yet: a quiet placeholder, not a failure.
    pub utd: bool,
    /// Sender avatar, from the per-message profile or the room member. Plain
    /// or encrypted (`com.beeper.per_message_profile.avatar_file`).
    pub sender_avatar: Option<Avatar>,
    /// The event content this row forwards as (relations and reply fallback
    /// already stripped), or `None` for a row with nothing to forward. A live
    /// row carries its raw `url`/`file`, so a forward reuses the blob; the mock
    /// builds a body-only stand-in on demand.
    pub forward: Option<crate::forward::ForwardContent>,
}

impl Msg {
    pub fn new(
        id: impl Into<String>,
        sender: impl Into<String>,
        body: impl Into<String>,
        mine: bool,
        ts: i64,
    ) -> Msg {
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
            media_spec: None,
            reply: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            link_preview: None,
            tick: Tick::None,
            fresh: false,
            edited: false,
            redacted: false,
            utd: false,
            sender_avatar: None,
            forward: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Accounts
// ---------------------------------------------------------------------------

/// One bridge login's state. `com.beeper.bridge_state` sends ten coarse states;
/// the accounts surface must show every one of them (the ux-spec vocabulary).
/// The older five-variant model could
/// not tell "backfilling" from "connecting" or "needs attention" from
/// "bridge unreachable", which is exactly the difference that decides whether
/// the row offers Reconnect, Restart or nothing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AccountState {
    Connected,
    Connecting,
    Backfilling,
    TransientDisconnect,
    /// The network signed the login out; the row's CTA re-runs the flow.
    BadCredentials,
    LoggedOut,
    /// The bridge reported an unexpected error; Restart is the CTA.
    UnknownError,
    BridgeUnreachable,
    Starting,
    Unconfigured,
    Disconnected,
    Unknown,
}

impl AccountState {
    /// Every state the accounts surface must be able to render, in the order
    /// the probe listed them.
    pub const ALL: [AccountState; 10] = [
        AccountState::Connected,
        AccountState::Connecting,
        AccountState::Backfilling,
        AccountState::TransientDisconnect,
        AccountState::BadCredentials,
        AccountState::LoggedOut,
        AccountState::UnknownError,
        AccountState::BridgeUnreachable,
        AccountState::Starting,
        AccountState::Unconfigured,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AccountState::Connected => "Connected",
            AccountState::Connecting => "Connecting…",
            AccountState::Backfilling => "Backfilling…",
            AccountState::TransientDisconnect => "Temporary disconnect",
            AccountState::BadCredentials => "Reconnect required",
            AccountState::LoggedOut => "Logged out",
            AccountState::UnknownError => "Needs attention",
            AccountState::BridgeUnreachable => "Bridge unreachable",
            AccountState::Starting => "Starting…",
            AccountState::Unconfigured => "Not set up",
            AccountState::Disconnected => "Disconnected",
            AccountState::Unknown => "Unknown",
        }
    }

    /// One friendly sentence, never the bridge's raw wording.
    pub fn detail(self) -> &'static str {
        match self {
            AccountState::Connected => "Messages are flowing normally.",
            AccountState::Connecting => "Reaching the network.",
            AccountState::Backfilling => "Importing older messages.",
            AccountState::TransientDisconnect => "The network blipped; this retries on its own.",
            AccountState::BadCredentials => "The network signed this account out.",
            AccountState::LoggedOut => "This network is no longer linked.",
            AccountState::UnknownError => "The bridge reported an unexpected error.",
            AccountState::BridgeUnreachable => "Beeper's bridge for this network is down.",
            AccountState::Starting => "The bridge is starting.",
            AccountState::Unconfigured => "This network has not been set up yet.",
            AccountState::Disconnected => "This account is offline.",
            AccountState::Unknown => "Waiting for the bridge to report a state.",
        }
    }

    /// The row needs the user before it can receive messages again.
    pub fn needs_attention(self) -> bool {
        matches!(
            self,
            AccountState::BadCredentials
                | AccountState::LoggedOut
                | AccountState::UnknownError
                | AccountState::BridgeUnreachable
                | AccountState::Unconfigured
        )
    }

    /// Whether this state belongs to an account the user actually set up.
    ///
    /// Beeper reports a bridge the user has not linked (and every bridge before
    /// its first state arrives) too: `Unconfigured` and `Unknown` name an
    /// account that exists only as an inventory entry. Every other state —
    /// including the broken ones (`LoggedOut`, `Disconnected`, `BadCredentials`)
    /// — names a login that was set up, so its network stays visible and its
    /// state can prompt a fix.
    pub fn is_set_up(self) -> bool {
        !matches!(self, AccountState::Unconfigured | AccountState::Unknown)
    }

    /// On its way: the row shows progress, not an action.
    pub fn is_pending(self) -> bool {
        matches!(
            self,
            AccountState::Connecting
                | AccountState::Backfilling
                | AccountState::Starting
                | AccountState::TransientDisconnect
        )
    }

    /// What the row's button does. Kept as data so the view and the tests name
    /// the same action; the wizard owns what each one opens.
    pub fn action(self) -> Option<AccountAction> {
        match self {
            AccountState::BadCredentials | AccountState::LoggedOut => {
                Some(AccountAction::Reconnect)
            }
            AccountState::UnknownError => Some(AccountAction::Restart),
            AccountState::BridgeUnreachable => Some(AccountAction::OpenNative),
            AccountState::Unconfigured => Some(AccountAction::SetUp),
            _ => None,
        }
    }

    pub fn from_bridge(state: &str) -> AccountState {
        match state.to_ascii_lowercase().as_str() {
            "connected" | "running" | "ok" | "healthy" => AccountState::Connected,
            "connecting" => AccountState::Connecting,
            "backfilling" => AccountState::Backfilling,
            "transient_disconnect" | "transient-disconnect" | "temporary_disconnect" => {
                AccountState::TransientDisconnect
            }
            "bad_credentials" | "bad-credentials" | "reconnect_required" | "attention_required" => {
                AccountState::BadCredentials
            }
            "logged_out" | "logged-out" | "loggedout" => AccountState::LoggedOut,
            "unknown_error" | "error" | "broken" => AccountState::UnknownError,
            "bridge_unreachable" | "bridge-unreachable" => AccountState::BridgeUnreachable,
            "starting" => AccountState::Starting,
            "unconfigured" | "not_configured" | "unconfigured_bridge" => AccountState::Unconfigured,
            "syncing" => AccountState::Connecting,
            "disconnected" | "offline" | "down" => AccountState::Disconnected,
            _ => AccountState::Unknown,
        }
    }
}

/// The row-level action the accounts surface offers, named once.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AccountAction {
    Reconnect,
    Restart,
    OpenNative,
    SetUp,
}

impl AccountAction {
    pub fn label(self) -> &'static str {
        match self {
            AccountAction::Reconnect => "Reconnect",
            AccountAction::Restart => "Restart",
            AccountAction::OpenNative => "Open native app",
            AccountAction::SetUp => "Set up",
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

impl Account {
    /// Whether this login's bridge runs on *this* machine.
    ///
    /// Only Beeper local bridges do, and `com.beeper.bridge_state` names them
    /// with a `local-` bridge id (their rooms live on `*.beeper.local`). The
    /// network is not a signal: Google Messages (`gmessages`/SMS) and iMessage
    /// are cloud bridges that reach the user's phone or Apple ID from Beeper's
    /// servers, so they belong under "Cloud" even though the messages arrive on
    /// a phone. Self-hosted (`isSelfHosted`) bridges are still remote.
    pub fn is_on_device(&self) -> bool {
        self.bridge_id
            .trim()
            .to_ascii_lowercase()
            .starts_with("local-")
    }

    /// The id the new-chat backend takes for this login. It is a UI-side key
    /// (bridge + login), not a Beeper wire id: one bridge can have several
    /// logins (Slack workspaces), and the provisioning API takes `login_id`.
    pub fn account_id(&self) -> String {
        match self
            .login_id
            .as_deref()
            .map(str::trim)
            .filter(|login| !login.is_empty())
        {
            Some(login) => format!("{}/{}", self.bridge_id, login),
            None => self.bridge_id.clone(),
        }
    }
}

impl Account {
    /// Split [`Account::account_id`] back into the bridge and login a live
    /// backend needs for provisioning.
    pub fn split_account_id(account_id: &str) -> (&str, Option<&str>) {
        match account_id.split_once('/') {
            Some((bridge, login)) => (bridge, Some(login)),
            None => (account_id, None),
        }
    }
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

/// The network chips the inbox should offer, in [`Network::ALL`] order.
///
/// A network appears when it has a chat (inbox or archive — `Chat::archived`
/// is a flag on the same list), when it has an account the user set up (see
/// [`AccountState::is_set_up`]), or when it is the filter currently selected,
/// so the chip under the pointer never vanishes when the last chat on it is
/// archived or deleted. A network with only an `Unconfigured`/`Unknown`
/// inventory entry and no chats cannot list anything: Beeper's cloud iMessage
/// or SMS appears in `com.beeper.bridge_state` before the phone is linked, and
/// a chip for it advertises a network the user has not connected.
pub fn visible_networks(
    chats: &[Chat],
    accounts: &[Account],
    selected: Option<Network>,
) -> Vec<Network> {
    Network::ALL
        .into_iter()
        .filter(|net| {
            Some(*net) == selected
                || chats.iter().any(|c| c.network == *net)
                || accounts
                    .iter()
                    .any(|a| a.network == *net && a.state.is_set_up())
        })
        .collect()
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
    fn avatar_fields_prefer_the_encrypted_file() {
        let file = serde_json::json!({
            "url": "mxc://beeper.com/enc",
            "key": { "kty": "oct", "alg": "A256CTR", "k": "b64key", "ext": true },
            "iv": "b64iv",
            "hashes": { "sha256": "b64hash" },
            "v": "v2"
        });
        let plain = Avatar::from_fields(Some("mxc://beeper.com/plain"), None).expect("plain");
        assert_eq!(plain.mxc, "mxc://beeper.com/plain");
        assert!(plain.encrypted.is_none());

        let encrypted =
            Avatar::from_fields(Some("mxc://beeper.com/plain"), Some(&file)).expect("encrypted");
        assert_eq!(encrypted.mxc, "mxc://beeper.com/enc");
        assert!(encrypted.encrypted.is_some());

        let only_file = Avatar::from_fields(None, Some(&file)).expect("file only");
        assert_eq!(only_file.mxc, "mxc://beeper.com/enc");

        // `m.room.avatar` can put the mxc in `url` and only the key in `file`.
        let key_only = serde_json::json!({ "v": "v2", "iv": "x", "key": {}, "hashes": {} });
        let borrowed =
            Avatar::from_fields(Some("mxc://beeper.com/shared"), Some(&key_only)).expect("borrow");
        assert_eq!(borrowed.mxc, "mxc://beeper.com/shared");
        assert!(borrowed.encrypted.is_some());

        assert!(Avatar::from_fields(None, None).is_none());
        assert!(Avatar::from_fields(Some(""), None).is_none());
        assert!(Avatar::from_fields(None, Some(&serde_json::json!("nope"))).is_none());
        assert!(Avatar::from_fields(None, Some(&serde_json::json!({ "url": "" }))).is_none());
    }

    #[test]
    fn an_avatar_spec_is_a_square_crop_with_the_same_key_either_way() {
        let plain = Avatar::plain("mxc://beeper.com/a");
        let encrypted = Avatar::encrypted("mxc://beeper.com/a", serde_json::json!({}));
        assert!(plain.spec().avatar && !plain.spec().is_encrypted());
        assert!(encrypted.spec().avatar && encrypted.spec().is_encrypted());
        assert_eq!(plain.spec().cache_key(40), encrypted.spec().cache_key(40));
        assert!(Avatar::default().is_empty());
    }

    #[test]
    fn bridge_ids_map_to_the_six_badges() {
        assert_eq!(Network::from_bridge_id("whatsapp"), Network::WhatsApp);
        assert_eq!(Network::from_bridge_id("gmessages"), Network::Sms);
        assert_eq!(Network::from_bridge_id("imessage"), Network::IMessage);
        assert_eq!(Network::from_bridge_id("slack"), Network::Other);
    }

    fn account(network: Network, bridge_id: &str) -> Account {
        Account {
            network,
            display_name: String::new(),
            state: AccountState::Connected,
            bridge_id: bridge_id.into(),
            login_id: None,
            username: None,
            message: None,
        }
    }

    #[test]
    fn only_local_bridges_are_on_device() {
        // Google Messages/SMS and iMessage are cloud bridges: the phone (or
        // Apple ID) is remote, not this machine. Grouping by network put the
        // Google SMS login under "ON THIS DEVICE" (booplet-mce).
        assert!(!account(Network::Sms, "gmessages").is_on_device());
        assert!(!account(Network::Sms, "sms").is_on_device());
        assert!(!account(Network::IMessage, "imessage").is_on_device());
        assert!(!account(Network::IMessage, "imessagecloud").is_on_device());
        assert!(!account(Network::WhatsApp, "whatsapp").is_on_device());
        // A Beeper local bridge is the only on-device kind, and the bridge id
        // says so (the network it carries is irrelevant).
        assert!(account(Network::WhatsApp, "local-whatsapp").is_on_device());
        assert!(account(Network::Sms, "LOCAL-gmessages").is_on_device());
        // No bridge id (an inferred account) is never claimed to be local.
        assert!(!account(Network::Other, "").is_on_device());
    }

    #[test]
    fn every_network_has_a_distinct_badge_and_colour_slot() {
        // `ALL` is the mock's set; `Other` is what the live mapper falls back to
        // for a bridge it does not know. Both paths must be distinguishable.
        let mut networks = Network::ALL.to_vec();
        networks.push(Network::Other);
        let mut badges = std::collections::HashSet::new();
        let mut slots = std::collections::HashSet::new();
        for net in networks {
            assert!(!net.badge().trim().is_empty(), "{net:?} has a badge");
            assert!(
                badges.insert(net.badge()),
                "{net:?} reuses {:?}",
                net.badge()
            );
            assert!(
                slots.insert(net.accent_slot()),
                "{net:?} reuses a colour slot"
            );
        }
        // The two that used to collide: SMS and Signal.
        assert_ne!(Network::Sms.badge(), Network::Signal.badge());
    }

    fn account_with(network: Network, state: AccountState) -> Account {
        Account {
            state,
            ..account(network, network.id())
        }
    }

    #[test]
    fn network_chips_need_a_chat_or_a_set_up_account() {
        // Nothing set up: no chips at all.
        assert!(visible_networks(&[], &[], None).is_empty());

        // A chat alone earns a chip — archived counts too, because the Archive
        // is a flag on the same list.
        let mut archived = Chat::empty("a", "Old", Network::WhatsApp);
        archived.archived = true;
        assert_eq!(
            visible_networks(&[archived], &[], None),
            vec![Network::WhatsApp]
        );

        // A set-up account alone earns a chip, including a broken one (its red
        // dot is how the user finds the fix), in `Network::ALL` order.
        let accounts = [
            account_with(Network::Discord, AccountState::Connected),
            account_with(Network::Signal, AccountState::LoggedOut),
        ];
        assert_eq!(
            visible_networks(&[], &accounts, None),
            vec![Network::Signal, Network::Discord]
        );

        // An inventory entry the user never linked (Beeper's cloud iMessage and
        // SMS before setup) does not.
        let unused = [
            account_with(Network::IMessage, AccountState::Unconfigured),
            account_with(Network::Sms, AccountState::Unknown),
        ];
        assert!(visible_networks(&[], &unused, None).is_empty());

        // ...but the selected network keeps its chip while its chats change.
        assert_eq!(
            visible_networks(&[], &unused, Some(Network::IMessage)),
            vec![Network::IMessage]
        );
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

    #[test]
    fn avatar_specs_are_square_and_media_keys_include_the_size() {
        let avatar = MediaSpec::avatar("mxc://beeper.com/a");
        assert!(avatar.avatar);
        assert!((avatar.aspect - 1.0).abs() < f32::EPSILON);
        assert_eq!(avatar.cache_key(32), "avatar:mxc://beeper.com/a:32");
        assert_eq!(avatar.cache_key(0), "avatar:mxc://beeper.com/a:1");

        let mut photo = MediaSpec::avatar("mxc://beeper.com/p");
        photo.avatar = false;
        assert_ne!(photo.cache_key(32), avatar.cache_key(32));
    }
}
