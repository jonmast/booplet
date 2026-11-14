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
        }
    }

    pub fn reads_receipts(self) -> bool {
        // Slack/Discord have no read receipts; iMessage is unreliable.
        !matches!(self, Network::Discord)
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
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AccountState {
    Connected,
    Connecting,
    Disconnected,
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

    pub fn modify(&self, f: impl FnOnce(&mut ChatData)) {
        f(&mut self.imp().data.borrow_mut());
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
}

// ---------------------------------------------------------------------------
// TimelineItem (messages + day dividers + notices flattened for one ListView)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TimelineKind {
    Divider,
    Message,
    Notice,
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

    impl ObjectImpl for ChatSummary {}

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
            AccountData {
                network: Network::Sms,
                display: String::new(),
                state: AccountState::Connected,
            }
        }
    }
}
