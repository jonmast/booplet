//! View-model layer: plain data structs wrapped in `glib::Object`s so they can live
//! in a `gio::ListStore` / `GtkListView`, plus the network + status enums.
//!
//! Nothing in here knows about GTK widgets or about the real Beeper backend: a
//! `Backend` (see `backend.rs`) produces these objects, the UI only consumes them.

use std::cell::RefCell;
use std::sync::OnceLock;

use gtk::glib;
use gtk::glib::prelude::*;
use gtk::glib::subclass::prelude::*;

use crate::util;

// ---------------------------------------------------------------------------
// Enums
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Network {
    IMessage,
    Sms,
    WhatsApp,
    Signal,
    Telegram,
    Discord,
    /// A bridged network outside the six first-class ones (Slack, Instagram…).
    /// It keeps its own neutral badge instead of borrowing another network's.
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

    /// Longer description used in the chat header subtitle / accounts.
    pub fn account_label(self) -> &'static str {
        match self {
            Network::IMessage => "iMessage · Apple ID",
            Network::Sms => "SMS · Google Messages",
            Network::WhatsApp => "WhatsApp · +1 415 555 0142",
            Network::Signal => "Signal · linked device",
            Network::Telegram => "Telegram · @jon",
            Network::Discord => "Discord · jon#4021",
            Network::Other => "Bridged network",
        }
    }

    pub fn reads_receipts(self) -> bool {
        // Slack/Discord have no read receipts; iMessage is unreliable.
        !matches!(self, Network::Discord | Network::Other)
    }

    pub fn supports_reactions(self) -> bool {
        !matches!(self, Network::Sms)
    }

    pub fn from_id(id: &str) -> Option<Network> {
        Network::ALL.into_iter().find(|n| n.id() == id)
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
    /// `imessage`, …) onto a UI badge.
    pub fn from_bridge_id(id: &str) -> Network {
        match id {
            "imessage" => Network::IMessage,
            "sms" | "gmessages" | "gvoice" => Network::Sms,
            "whatsapp" => Network::WhatsApp,
            "signal" => Network::Signal,
            "telegram" => Network::Telegram,
            "discord" => Network::Discord,
            _ => Network::Other,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SendStatus {
    /// Not a message we sent.
    None,
    Sending,
    Sent,
    Delivered,
    Read,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MediaKind {
    None,
    Image,
    Video,
    Voice,
    Sticker,
    File,
}

impl MediaKind {
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::None => "",
            MediaKind::Image => "Photo",
            MediaKind::Video => "Video · 0:38",
            MediaKind::Voice => "Voice message · 0:42",
            MediaKind::Sticker => "Sticker",
            MediaKind::File => "document.pdf",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Reaction {
    pub emoji: String,
    pub count: u32,
    pub mine: bool,
}

#[derive(Clone, Debug)]
pub struct ReplyRef {
    pub sender: String,
    pub excerpt: String,
}

#[derive(Clone, Debug)]
pub struct LinkPreview {
    pub title: String,
    pub domain: String,
    pub description: String,
    pub seed: u64,
    /// Canonical URL the card opens (falls back to `https://domain`).
    pub url: String,
    /// Some networks send a preview without the OG image; the card then gives
    /// the text the full width instead of a coloured placeholder tile.
    pub has_image: bool,
}

/// The full `com.beeper.bridge_state` vocabulary a client has to render
/// (docs/research/02-beeper-protocol.md §2.3), collapsed only where two states
/// mean the same thing to a person (`CONNECTED` and `RUNNING`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AccountState {
    #[default]
    Connected,
    Connecting,
    Backfilling,
    TransientDisconnect,
    BadCredentials,
    LoggedOut,
    UnknownError,
    BridgeUnreachable,
    Starting,
    Unconfigured,
}

impl AccountState {
    pub fn from_bridge(raw: &str) -> Self {
        match raw.trim().to_ascii_uppercase().as_str() {
            "CONNECTED" | "RUNNING" => AccountState::Connected,
            "CONNECTING" => AccountState::Connecting,
            "BACKFILLING" => AccountState::Backfilling,
            "TRANSIENT_DISCONNECT" => AccountState::TransientDisconnect,
            "BAD_CREDENTIALS" => AccountState::BadCredentials,
            "LOGGED_OUT" | "DELETED" => AccountState::LoggedOut,
            "BRIDGE_UNREACHABLE" => AccountState::BridgeUnreachable,
            "STARTING" => AccountState::Starting,
            "UNCONFIGURED" => AccountState::Unconfigured,
            _ => AccountState::UnknownError,
        }
    }

    /// Chip text on the Accounts screen.
    pub fn chip_label(self) -> &'static str {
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
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            AccountState::Connected => "Messages are flowing normally.",
            AccountState::Connecting => "Reaching the network.",
            AccountState::Backfilling => "Importing older messages.",
            AccountState::TransientDisconnect => "The network blipped; this retries automatically.",
            AccountState::BadCredentials => "The network signed this account out.",
            AccountState::LoggedOut => "This network is no longer linked.",
            AccountState::UnknownError => "The bridge reported an unexpected error.",
            AccountState::BridgeUnreachable => "Beeper's bridge for this network is down.",
            AccountState::Starting => "The bridge is starting.",
            AccountState::Unconfigured => "This bridge has not been configured yet.",
        }
    }

    /// Red/amber "something is wrong" state for the rail ✕ and inbox banner.
    pub fn needs_attention(self) -> bool {
        matches!(
            self,
            AccountState::BadCredentials
                | AccountState::LoggedOut
                | AccountState::UnknownError
                | AccountState::BridgeUnreachable
        )
    }

    pub fn is_pending(self) -> bool {
        matches!(
            self,
            AccountState::Connecting
                | AccountState::Backfilling
                | AccountState::Starting
                | AccountState::TransientDisconnect
        )
    }

    pub fn dot_class(self) -> &'static str {
        match self {
            AccountState::Connected => "ok",
            AccountState::Connecting | AccountState::Backfilling | AccountState::Starting => {
                "pending"
            }
            AccountState::TransientDisconnect | AccountState::Unconfigured => "warn",
            AccountState::BadCredentials
            | AccountState::LoggedOut
            | AccountState::UnknownError
            | AccountState::BridgeUnreachable => "error",
        }
    }

    /// CTA offered by the bridge (`user_action`) for this state.
    pub fn default_action(self) -> Option<UserAction> {
        match self {
            AccountState::BadCredentials | AccountState::LoggedOut => Some(UserAction::Reconnect),
            AccountState::UnknownError => Some(UserAction::Restart),
            AccountState::BridgeUnreachable => Some(UserAction::OpenNative),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UserAction {
    Reconnect,
    Restart,
    OpenNative,
}

impl UserAction {
    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "RELOGIN" | "RECONNECT" => Some(UserAction::Reconnect),
            "RESTART" => Some(UserAction::Restart),
            "OPEN_NATIVE" => Some(UserAction::OpenNative),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            UserAction::Reconnect => "Reconnect",
            UserAction::Restart => "Restart",
            UserAction::OpenNative => "Open native app",
        }
    }
}

// ---------------------------------------------------------------------------
// ChatSummary
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct ChatData {
    pub id: String,
    pub name: String,
    pub network: Network,
    pub is_dm: bool,
    pub preview: String,
    /// Unix seconds of the last activity.
    pub ts: i64,
    pub unread: u32,
    pub pinned: bool,
    pub muted: bool,
    pub archived: bool,
    pub low_priority: bool,
    pub favorite: bool,
    pub draft: bool,
    pub mention: bool,
    pub send_status: SendStatus,
    /// Number of people in the conversation.
    pub members: u32,
    pub avatar_seed: u64,
    pub avatar_label: String,
    /// Name looks like a phone number / shortcode (avatar shows a handset).
    pub avatar_phone: bool,
    /// Group participants, used for composite avatars and the typing indicator.
    pub member_names: Vec<String>,
    /// Name shown on the last incoming message (used to rebuild the timeline tail).
    pub last_sender: String,
    /// Spaces, bridge-bot management rooms and `exclude_from_timeline` rooms.
    /// They stay in the store (so diff indices line up) but never render.
    pub hidden: bool,
    /// `mxc://` avatar from room state (set by the bridge for bridged rooms).
    pub avatar_url: Option<String>,
}

impl ChatData {
    pub fn new(id: impl Into<String>, name: impl Into<String>, network: Network) -> Self {
        let name = name.into();
        let seed = util::hash64(&name);
        ChatData {
            avatar_phone: util::is_phone_like(&name),
            id: id.into(),
            avatar_label: util::initials(&name),
            avatar_seed: seed,
            name: name.clone(),
            network,
            is_dm: true,
            preview: String::new(),
            ts: util::now_secs(),
            unread: 0,
            pinned: false,
            muted: false,
            archived: false,
            low_priority: false,
            favorite: false,
            draft: false,
            mention: false,
            send_status: SendStatus::None,
            members: 2,
            member_names: Vec::new(),
            last_sender: name.clone(),
            hidden: false,
            avatar_url: None,
        }
    }
}

glib::wrapper! {
    pub struct ChatSummary(ObjectSubclass<imp::ChatSummary>);
}

impl ChatSummary {
    pub fn new(data: ChatData) -> Self {
        let obj: Self = glib::Object::new();
        *obj.imp().data.borrow_mut() = data;
        obj
    }

    pub fn data(&self) -> std::cell::Ref<'_, ChatData> {
        self.imp().data.borrow()
    }

    /// Mutate the row and notify bound widgets.
    ///
    /// The write guard is dropped **before** `changed` is emitted. Handlers may
    /// re-enter this object (a row rebind reading `data()`, the live room-diff
    /// adapter, a draft preview update), and emitting while the `RefCell` is
    /// borrowed aborts the process (`RefCell already borrowed`).
    pub fn modify(&self, f: impl FnOnce(&mut ChatData)) {
        {
            let mut data = self.imp().data.borrow_mut();
            f(&mut data);
        }
        // Rows keep their item object when the sort model reorders them, so a
        // model diff alone does not re-bind them. Emit so bound rows refresh
        // labels in place (preview, time, ticks, unread state).
        self.emit_by_name::<()>("changed", &[]);
    }
}

// ---------------------------------------------------------------------------
// Message
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct MsgData {
    pub id: u64,
    pub sender: String,
    pub sender_seed: u64,
    pub is_me: bool,
    pub body: String,
    pub ts: i64,
    pub reactions: Vec<Reaction>,
    pub reply_to: Option<ReplyRef>,
    pub status: SendStatus,
    pub link_preview: Option<LinkPreview>,
    pub media: MediaKind,
    pub edited: bool,
    /// Group chat first message of the day shows a sender name.
    pub show_sender: bool,
    /// Matrix event id (live backend); used for delivery-tick updates.
    pub event_id: Option<String>,
    /// Could not be decrypted: render a quiet placeholder.
    pub utd: bool,
    /// Redacted: render a quiet deletion placeholder.
    pub deleted: bool,
    /// Opaque id understood by the live backend's media loader.
    pub media_id: Option<String>,
    /// Voice/video duration in milliseconds, when known.
    pub media_duration_ms: Option<u64>,
    /// Sender avatar (per-message profile or room member), `mxc://`.
    pub avatar_url: Option<String>,
    /// `info.blurhash` from the media event: a tiny placeholder while loading.
    pub blurhash: Option<String>,
    /// `info.w/h` aspect (height / width); the card and viewer use it.
    pub media_aspect: Option<f32>,
}

/// One entry in a gallery: consecutive image/video messages are shown as a
/// grid and opened together in the viewer.
#[derive(Clone, Debug)]
pub struct GalleryItem {
    pub media_id: Option<String>,
    pub seed: u64,
    pub video: bool,
    pub duration_ms: Option<u64>,
    pub blurhash: Option<String>,
    pub aspect: f32,
}

impl MsgData {
    pub fn text(sender: impl Into<String>, body: impl Into<String>, ts: i64, is_me: bool) -> Self {
        let sender = sender.into();
        MsgData {
            sender_seed: util::hash64(&sender),
            sender,
            id: 0,
            is_me,
            body: body.into(),
            ts,
            reactions: Vec::new(),
            reply_to: None,
            status: SendStatus::None,
            link_preview: None,
            media: MediaKind::None,
            edited: false,
            show_sender: true,
            event_id: None,
            utd: false,
            deleted: false,
            media_id: None,
            media_duration_ms: None,
            avatar_url: None,
            blurhash: None,
            media_aspect: None,
        }
    }

    pub fn gallery_item(&self) -> Option<GalleryItem> {
        match self.media {
            MediaKind::Image | MediaKind::Video => Some(GalleryItem {
                media_id: self.media_id.clone(),
                seed: self.id ^ self.ts as u64,
                video: self.media == MediaKind::Video,
                duration_ms: self.media_duration_ms,
                blurhash: self.blurhash.clone(),
                aspect: self.media_aspect.unwrap_or(0.72),
            }),
            _ => None,
        }
    }
}

glib::wrapper! {
    pub struct MessageObject(ObjectSubclass<imp::MessageObject>);
}

impl MessageObject {
    pub fn new(data: MsgData) -> Self {
        let obj: Self = glib::Object::new();
        *obj.imp().data.borrow_mut() = data;
        obj
    }

    pub fn data(&self) -> std::cell::Ref<'_, MsgData> {
        self.imp().data.borrow()
    }

    pub fn ts(&self) -> i64 {
        self.imp().data.borrow().ts
    }

    pub fn status(&self) -> SendStatus {
        self.imp().data.borrow().status
    }

    pub fn set_status(&self, status: SendStatus) {
        if self.imp().data.borrow().status == status {
            return;
        }
        self.imp().data.borrow_mut().status = status;
        self.emit_by_name::<()>("status-changed", &[]);
    }

    /// Mutate the message in place (edit, reaction toggle, redaction) and
    /// notify bound rows. The object identity is preserved so the timeline
    /// store and the backend keep agreeing.
    pub fn update(&self, f: impl FnOnce(&mut MsgData)) {
        f(&mut self.imp().data.borrow_mut());
        self.emit_by_name::<()>("status-changed", &[]);
    }
}

// ---------------------------------------------------------------------------
// TimelineItem (messages + day dividers + notices flattened for one ListView)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TimelineKind {
    Divider,
    Message,
    Notice,
    /// Consumed by the mapper; the row must take no space.
    Hidden,
}

glib::wrapper! {
    pub struct TimelineItem(ObjectSubclass<imp::TimelineItem>);
}

#[derive(Clone, Default)]
pub struct TimelineData {
    pub kind: Option<TimelineKind>,
    pub label: String,
    pub message: Option<MessageObject>,
    pub first_in_group: bool,
    pub last_in_group: bool,
    pub sender_color_index: usize,
    pub time_label: String,
    pub show_sender: bool,
    pub accent: bool,
}

impl TimelineItem {
    pub fn divider(label: impl Into<String>) -> Self {
        let obj: Self = glib::Object::new();
        {
            let imp = obj.imp();
            let mut d = imp.data.borrow_mut();
            d.kind = Some(TimelineKind::Divider);
            d.label = label.into();
        }
        obj
    }

    pub fn divider_accent(label: impl Into<String>) -> Self {
        let obj = Self::divider(label);
        obj.imp().data.borrow_mut().accent = true;
        obj
    }

    pub fn notice(label: impl Into<String>) -> Self {
        let obj: Self = glib::Object::new();
        {
            let imp = obj.imp();
            let mut d = imp.data.borrow_mut();
            d.kind = Some(TimelineKind::Notice);
            d.label = label.into();
        }
        obj
    }

    pub fn hidden() -> Self {
        let obj: Self = glib::Object::new();
        obj.imp().data.borrow_mut().kind = Some(TimelineKind::Hidden);
        obj
    }

    pub fn message(
        message: MessageObject,
        first_in_group: bool,
        last_in_group: bool,
        sender_color_index: usize,
        time_label: String,
        show_sender: bool,
    ) -> Self {
        let obj: Self = glib::Object::new();
        {
            let imp = obj.imp();
            let mut d = imp.data.borrow_mut();
            d.kind = Some(TimelineKind::Message);
            d.message = Some(message);
            d.first_in_group = first_in_group;
            d.last_in_group = last_in_group;
            d.sender_color_index = sender_color_index;
            d.time_label = time_label;
            d.show_sender = show_sender;
        }
        obj
    }

    pub fn data(&self) -> std::cell::Ref<'_, TimelineData> {
        self.imp().data.borrow()
    }
}

// ---------------------------------------------------------------------------
// Account (spacebar rail)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct AccountData {
    pub network: Network,
    pub display: String,
    pub state: AccountState,
    /// Bridge ID (`whatsapp`, `whatsappgo`, `slackgo.TEAM-USER`, …).
    pub bridge_id: String,
    /// Remote login ID used by provisioning reconnect (`login_id`).
    pub login_id: String,
    pub username: Option<String>,
    /// Remote profile avatar (`mxc://`).
    pub avatar_url: Option<String>,
    /// The bridge's CTA, if it sent one.
    pub user_action: Option<UserAction>,
    /// Human error/detail text from `remoteState.message`.
    pub message: Option<String>,
    /// Raw bridge state string, kept for the "as reported" tooltip.
    pub raw_state: String,
}

impl AccountData {
    pub fn new(network: Network, display: impl Into<String>, state: AccountState) -> Self {
        Self {
            network,
            display: display.into(),
            state,
            bridge_id: String::new(),
            login_id: String::new(),
            username: None,
            avatar_url: None,
            user_action: None,
            message: None,
            raw_state: String::new(),
        }
    }

    pub fn action(&self) -> Option<UserAction> {
        self.user_action.or_else(|| self.state.default_action())
    }

    pub fn subtitle(&self) -> String {
        match (&self.username, &self.message) {
            (Some(user), _) if !user.trim().is_empty() => {
                let user = user.trim();
                // Only handles get an `@`; an email address already carries one
                // (`@jon@icloud.com` double-prefixed it).
                if user.starts_with('@') || user.contains('@') {
                    user.to_owned()
                } else {
                    format!("@{user}")
                }
            }
            (_, Some(msg)) if !msg.trim().is_empty() => msg.clone(),
            _ => self.network.account_label().to_owned(),
        }
    }
}

glib::wrapper! {
    pub struct AccountObject(ObjectSubclass<imp::AccountObject>);
}

impl AccountObject {
    pub fn new(data: AccountData) -> Self {
        let obj: Self = glib::Object::new();
        *obj.imp().data.borrow_mut() = data;
        obj
    }

    pub fn data(&self) -> std::cell::Ref<'_, AccountData> {
        self.imp().data.borrow()
    }
}

// ---------------------------------------------------------------------------
// Subclass implementations
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression: `changed` handlers may re-enter the same summary (row
    /// rebind, draft preview, live batch update). The write guard must be gone
    /// before the signal is emitted, otherwise GTK aborts with
    /// `RefCell already borrowed`.
    #[test]
    fn changed_handlers_can_re_enter_modify() {
        let chat = ChatSummary::new(ChatData::new("chat-1", "Tess Larsen", Network::Sms));
        let called = std::rc::Rc::new(std::cell::Cell::new(false));
        {
            let c2 = chat.clone();
            let called2 = called.clone();
            chat.connect_local("changed", false, move |_| {
                if !called2.replace(true) {
                    // Re-enter while the emission is in progress.
                    let muted = c2.data().muted;
                    c2.modify(|d| d.muted = !muted);
                }
                None
            });
        }
        chat.modify(|d| d.unread = 3);
        assert!(called.get(), "changed handler ran");
        assert!(chat.data().muted, "nested modify applied");
        assert_eq!(chat.data().unread, 3);
    }

    #[test]
    fn bridge_state_vocabulary_maps_to_chips_and_actions() {
        let cases = [
            ("RUNNING", AccountState::Connected, None),
            ("CONNECTED", AccountState::Connected, None),
            ("CONNECTING", AccountState::Connecting, None),
            ("BACKFILLING", AccountState::Backfilling, None),
            (
                "TRANSIENT_DISCONNECT",
                AccountState::TransientDisconnect,
                None,
            ),
            (
                "BAD_CREDENTIALS",
                AccountState::BadCredentials,
                Some(UserAction::Reconnect),
            ),
            (
                "LOGGED_OUT",
                AccountState::LoggedOut,
                Some(UserAction::Reconnect),
            ),
            (
                "UNKNOWN_ERROR",
                AccountState::UnknownError,
                Some(UserAction::Restart),
            ),
            (
                "BRIDGE_UNREACHABLE",
                AccountState::BridgeUnreachable,
                Some(UserAction::OpenNative),
            ),
        ];
        for (raw, state, action) in cases {
            assert_eq!(AccountState::from_bridge(raw), state, "{raw}");
            assert_eq!(state.default_action(), action, "{raw}");
            assert!(!state.chip_label().is_empty());
        }
        assert!(AccountState::BadCredentials.needs_attention());
        assert!(AccountState::TransientDisconnect.is_pending());
        assert!(!AccountState::Connected.needs_attention());
    }

    #[test]
    fn bridge_user_action_wire_names() {
        assert_eq!(
            UserAction::from_wire("RELOGIN"),
            Some(UserAction::Reconnect)
        );
        assert_eq!(UserAction::from_wire("RESTART"), Some(UserAction::Restart));
        assert_eq!(
            UserAction::from_wire("OPEN_NATIVE"),
            Some(UserAction::OpenNative)
        );
        assert_eq!(UserAction::from_wire(""), None);
    }

    #[test]
    fn account_subtitle_prefers_username_then_message() {
        let mut a = AccountData::new(Network::WhatsApp, "Jon", AccountState::Connected);
        assert!(!a.subtitle().is_empty());
        a.username = Some("@jonalvarez".into());
        assert_eq!(a.subtitle(), "@jonalvarez");
        a.username = Some("jonalvarez".into());
        assert_eq!(a.subtitle(), "@jonalvarez");
        a.username = Some("jon@icloud.com".into());
        assert_eq!(a.subtitle(), "jon@icloud.com");
        a.message = Some("Reconnect".into());
        assert_eq!(a.subtitle(), "jon@icloud.com");
        a.username = None;
        assert_eq!(a.subtitle(), "Reconnect");
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct ChatSummary {
        pub data: RefCell<ChatData>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ChatSummary {
        const NAME: &'static str = "BpChatSummary";
        type Type = super::ChatSummary;
        type ParentType = glib::Object;
    }

    impl ObjectImpl for ChatSummary {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| vec![glib::subclass::Signal::builder("changed").build()])
        }
    }

    impl Default for ChatData {
        fn default() -> Self {
            ChatData::new("", "", Network::Sms)
        }
    }

    #[derive(Default)]
    pub struct MessageObject {
        pub data: RefCell<MsgData>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessageObject {
        const NAME: &'static str = "BpMessage";
        type Type = super::MessageObject;
        type ParentType = glib::Object;
    }

    impl ObjectImpl for MessageObject {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: OnceLock<Vec<glib::subclass::Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| vec![glib::subclass::Signal::builder("status-changed").build()])
        }
    }

    impl Default for MsgData {
        fn default() -> Self {
            MsgData::text("", "", 0, false)
        }
    }

    #[derive(Default)]
    pub struct TimelineItem {
        pub data: RefCell<TimelineData>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TimelineItem {
        const NAME: &'static str = "BpTimelineItem";
        type Type = super::TimelineItem;
        type ParentType = glib::Object;
    }

    impl ObjectImpl for TimelineItem {}

    #[derive(Default)]
    pub struct AccountObject {
        pub data: RefCell<AccountData>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for AccountObject {
        const NAME: &'static str = "BpAccount";
        type Type = super::AccountObject;
        type ParentType = glib::Object;
    }

    impl ObjectImpl for AccountObject {}

    impl Default for AccountData {
        fn default() -> Self {
            AccountData::new(Network::Sms, String::new(), AccountState::Connected)
        }
    }
}
