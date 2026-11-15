//! The `Backend` boundary plus a deterministic `MockBackend` that fabricates a
//! realistic 1000-chat Beeper account (six networks, plausible timelines).
//!
//! The UI only ever talks to the trait, so wiring the real `beeper-lite-core`
//! sync/inbox model later means implementing `Backend` once — no widget changes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use beeper_lite_core::provision::Provisioning;

use crate::live::auth::AuthFlow;
use crate::live::proto::BackendEvent;
use crate::live::timeline::LiveTimeline;
use crate::model::*;
use crate::util::{self, hash64};

// ---------------------------------------------------------------------------
// Trait
// ---------------------------------------------------------------------------

/// What the composer may offer in one chat, derived from
/// `com.beeper.room_features` on the live backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChatCaps {
    /// Plain text messages are supported.
    pub text: bool,
    /// Replying to a specific message is supported.
    pub reply: bool,
}

impl ChatCaps {
    /// Nothing may be composed (read-only build, or a room the bridge does not
    /// let this client write to at all).
    pub const READ_ONLY: Self = Self {
        text: false,
        reply: false,
    };
    /// Both text and replies are available (native Matrix rooms, the mock).
    pub const FULL: Self = Self {
        text: true,
        reply: true,
    };
}

impl Default for ChatCaps {
    fn default() -> Self {
        Self::READ_ONLY
    }
}

pub trait Backend {
    fn account_name(&self) -> &str;
    fn accounts(&self) -> Vec<AccountObject>;
    fn chats(&self) -> Vec<ChatSummary>;
    fn messages(&self, chat_id: &str) -> Vec<MessageObject>;
    /// Send a message; the returned object starts as `Sending` and is moved to
    /// `Delivered` by the mock. Real backends would hand back a pending event id.
    fn send(&self, chat_id: &str, body: &str) -> MessageObject;
    /// Canned auto-reply used by the mock to make the demo feel alive.
    fn auto_reply(&self, chat_id: &str) -> (String, String);
    fn typing_after_send(&self, chat_id: &str) -> Option<String>;
    /// Display name of a participant who can be "typing" in this chat: never the
    /// group title itself.
    fn typing_member(&self, chat_id: &str) -> Option<String>;

    // -- live-backend extensions (defaults keep MockBackend untouched) -------

    /// True when the backend talks to a real Beeper/Matrix account.
    fn is_live(&self) -> bool {
        false
    }

    /// Whether the composer may send. The read-only test build returns false
    /// for live rooms; the mock can still send.
    fn can_send(&self) -> bool {
        true
    }

    /// Per-chat compose capabilities. The UI calls this when a chat opens (and
    /// after a room-features change) to grey out text/reply. Defaults follow
    /// `can_send`.
    fn chat_caps(&self, _chat_id: &str) -> ChatCaps {
        if self.can_send() {
            ChatCaps::FULL
        } else {
            ChatCaps::READ_ONLY
        }
    }

    /// Send `body`, optionally as a reply to `reply_to` (the target event id).
    ///
    /// Backends that render the local echo themselves (the mock) return the
    /// pending message object and the UI appends it. Live timelines return a
    /// placeholder and deliver the echo through the timeline diff stream; the
    /// UI must check [`Backend::echoes_via_timeline`] and, when true, skip both
    /// its own append and its local delivery timers.
    fn send_with_reply(&self, chat_id: &str, body: &str, _reply_to: Option<&str>) -> MessageObject {
        self.send(chat_id, body)
    }

    /// True when the local echo for a just-sent message arrives as a timeline
    /// diff (the live backend's timeline send/reply path).
    fn echoes_via_timeline(&self) -> bool {
        false
    }

    /// Retry a failed outgoing message. `msg` identifies the failed local echo;
    /// live backends abort that echo and resend its original content. Returns
    /// false when this backend does not handle live retries (the UI then runs
    /// its mock delivery simulation).
    fn retry_send(&self, _chat_id: &str, _msg: &MessageObject) -> bool {
        false
    }

    /// One-word build-mode badge (`"live"`) for the window title/header. `None`
    /// for read-only and mock builds.
    fn live_badge(&self) -> Option<&'static str> {
        None
    }

    // -- local message mutations (mock only; live is read-only) -------------

    /// Toggle `emoji` on `msg` and remember it across timeline rebuilds.
    /// Returns false when the room cannot be mutated (read-only build).
    fn react(&self, _chat_id: &str, _msg: &MessageObject, _emoji: &str) -> bool {
        false
    }

    /// Edit one of our own messages (mock only).
    fn edit(&self, _chat_id: &str, _msg: &MessageObject, _body: &str) -> bool {
        false
    }

    /// Redact one of our own messages (mock only).
    fn delete(&self, _chat_id: &str, _msg: &MessageObject) -> bool {
        false
    }

    /// Take the event channel once (live backend only).
    fn take_events(&self) -> Option<Receiver<BackendEvent>> {
        None
    }

    /// Login/recovery controller (live backend only).
    fn auth(&self) -> Option<Arc<AuthFlow>> {
        None
    }

    /// Lazily fetch an avatar at `px` logical pixels (2× is requested).
    fn request_avatar(&self, _mxc: &str, _px: u32) {}

    /// Lazily fetch a timeline image/file thumbnail.
    fn request_media(&self, _media_id: &str, _px: u32) {}

    /// Open a fresh matrix-sdk-ui timeline for one room. Dropping the returned
    /// value stops its subscription and releases the timeline.
    fn open_timeline(&self, _chat_id: &str, _network: Network) -> Option<LiveTimeline> {
        None
    }

    /// Incremental room-list diffs are the live backend's only source; the
    /// snapshot is used by `AppState::new` (empty for live).
    fn takes_room_diffs(&self) -> bool {
        false
    }

    /// bridgev2 provisioning client for add/reconnect flows. The live client
    /// only exists with `live-send`; the mock is always available.
    fn provisioner(&self) -> Option<Rc<dyn Provisioning>> {
        None
    }

    /// Participants for the Chat Info panel (lazily called when it opens).
    fn participants(&self, _chat_id: &str) -> Vec<String> {
        Vec::new()
    }

    /// Shared images/videos for the Chat Info media grid.
    fn shared_media(&self, _chat_id: &str) -> Vec<GalleryItem> {
        Vec::new()
    }

    /// A local file for voice/video playback when one is available without a
    /// network round-trip (mock assets). `None` means ask `request_media_file`.
    fn media_file(&self, _media_id: &str) -> Option<PathBuf> {
        None
    }

    /// Fetch a full (not thumbnail) encrypted/plain media file for playback.
    /// Returns false when this backend cannot do downloads.
    fn request_media_file(&self, _media_id: &str) -> bool {
        false
    }
}

/// Select the backend at startup. `BEEPER_MOCK=1` (or `BEEPER_BENCH=1`) keeps
/// the deterministic UI fixture; everything else opens the real account.
pub fn make_backend() -> Rc<dyn Backend> {
    let mock =
        std::env::var_os("BEEPER_MOCK").is_some() || std::env::var_os("BEEPER_BENCH").is_some();
    if mock {
        let count = std::env::var("BEEPER_MOCK_CHATS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(1000);
        mock_backend(count)
    } else {
        match crate::live::MatrixBackend::start() {
            Ok(backend) => backend as Rc<dyn Backend>,
            Err(e) => {
                eprintln!("beeper-lite: could not start the live backend: {e:#}");
                // A broken environment should still show a UI, with the error in
                // the onboarding screen rather than a blank window.
                crate::live::MatrixBackend::failed(format!("{e:#}")) as Rc<dyn Backend>
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Deterministic PRNG
// ---------------------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed ^ 0x9e37_79b9_7f4a_7c15)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next() % n }
    }

    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        if hi <= lo {
            lo
        } else {
            lo + (self.next() % ((hi - lo) as u64)) as i64
        }
    }

    fn chance(&mut self, p: f64) -> bool {
        (self.next() as f64 / u64::MAX as f64) < p
    }

    fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
        &v[self.below(v.len() as u64) as usize]
    }
}

// ---------------------------------------------------------------------------
// Mock data pools
// ---------------------------------------------------------------------------

const FIRST: &[&str] = &[
    "Maya", "Daniel", "Priya", "Tom", "Sofia", "Liam", "Noor", "Ethan", "Amara", "Jonas", "Elena",
    "Marcus", "Yuki", "Ines", "Omar", "Clara", "Felix", "Rosa", "Hugo", "Nadia", "Sam", "Leah",
    "Ben", "Anika", "Diego", "Freya", "Kai", "Zoe", "Ravi", "Mila", "Oskar", "Tess", "Andre",
    "Lina", "Noah", "Ivy", "Kofi", "Ruth", "Viktor", "Hana", "Miles", "Nora", "Pablo", "Sana",
    "Eli", "Greta", "Jae", "Lucia", "Theo", "Wren",
];

const LAST: &[&str] = &[
    "Chen",
    "Okafor",
    "Bauer",
    "Silva",
    "Kowalski",
    "Nakamura",
    "Haddad",
    "Larsen",
    "Moreau",
    "Rossi",
    "Novak",
    "Fischer",
    "Reyes",
    "Walter",
    "Ibrahim",
    "Sato",
    "Klein",
    "Duarte",
    "Meyer",
    "Ali",
    "Berger",
    "Costa",
    "Nguyen",
    "Olsen",
    "Petrov",
    "Quinn",
    "Rahman",
    "Varga",
    "Weiss",
    "Lindqvist",
    "Osei",
    "Ferreira",
    "Hartmann",
    "Yilmaz",
    "Kim",
    "Dubois",
    "Bianchi",
    "Andersen",
];

const GROUP_NAMES: &[(Network, &[&str])] = &[
    (
        Network::IMessage,
        &[
            "Sunday Hikers",
            "Family",
            "Apartment 4B",
            "Book Club",
            "Cabin Trip 🏔️",
            "Soccer Parents",
            "Maya & Tom",
            "Roomies",
            "Thanksgiving Plans",
            "Neighborhood Watch",
            "D&D Tuesdays",
        ],
    ),
    (
        Network::WhatsApp,
        &[
            "Familia ❤️",
            "München Crew",
            "Flat 12",
            "Choir Practice",
            "Ravi's Wedding",
            "Neighbours",
            "CS Study Group",
            "Lisbon Trip",
            "Cousins",
            "Wine & Cheese",
            "Football ⚽",
        ],
    ),
    (
        Network::Signal,
        &[
            "Privacy Book Club",
            "Node Ops",
            "Trail Running",
            "Crypto Tea",
            "Local Mesh",
            "Board Games",
            "Bike Repair",
            "Alice & Bob",
        ],
    ),
    (
        Network::Telegram,
        &[
            "Rust Daily · Updates",
            "Frontend Weekly",
            "Berlin Meetups",
            "Design Critique",
            "Cookbook Club",
            "Home Automation",
            "Photo Walks",
            "Type Nerdery",
            "Local First",
        ],
    ),
    (
        Network::Discord,
        &[
            "general — Rust Guild",
            "design-system",
            "gaming-night",
            "frontend-help",
            "MEE6",
            "Dyno",
            "Carl-bot",
            "release-plz",
            "off-topic",
        ],
    ),
    (
        Network::Sms,
        &[
            "Soccer carpool",
            "Family texts",
            "Book club",
            "Neighbours",
            "Work standup",
        ],
    ),
];

const INCOMING: &[&str] = &[
    "see you at 7 then",
    "haha that's amazing",
    "did you see the game last night?",
    "ok, sending it over now",
    "we should do this again soon",
    "totally forgot about that 😅",
    "can you pick up some oat milk on the way?",
    "just landed, will text when I'm out",
    "the new place looks great btw",
    "no way, really?",
    "I'll be there in 10",
    "yeah that works for me",
    "@you can you look at the doc before standup?",
    "running a bit late, sorry!",
    "have you tried the new coffee place on 4th?",
    "that photo is incredible 📸",
    "Let me check and get back to you",
    "ok I'm convinced",
    "we're outside whenever you're ready",
    "guess who I just ran into",
    "the build is green again 🎉",
    "can we move it to Thursday?",
    "This is the best thing I've read all week",
    "sounds good 👍",
];

const OWN: &[&str] = &[
    "on my way",
    "haha yes",
    "sounds good, see you then",
    "I'll take a look after lunch",
    "just sent you the file",
    "perfect, thanks!",
    "I can do Thursday",
    "that's wild 😂",
    "let me know how it goes",
    "grabbing coffee, want anything?",
    "I think we're overthinking it",
    "OK — booking it now",
    "will be there in 5",
    "sure thing",
    "let's talk about it tomorrow",
    "nice work on this 🎉",
    "adding it to the list",
    "good call",
];

const DISCORD_BODIES: &[&str] = &[
    "anyone around for a game later?",
    "pushed a fix to main",
    "this crate is so nice to use",
    "lol",
    "does anyone have the link to the design file?",
    "CI is failing on windows again",
    "making some coffee, back in 10",
    "that's a skill issue",
    "the new renderer is buttery smooth",
    "who's reviewing #482?",
    "gg",
    "I'll take a look after work",
    "we hit 1000 stars ⭐",
    "the type inference here is wild",
];

const TELEGRAM_BODIES: &[&str] = &[
    "📌 Weekly digest: 12 new crates, 3 releases",
    "the meetup is on the 21st, RSVP in the pinned message",
    "found a great article on incremental rendering",
    "does the venue have parking?",
    "photos from Saturday are up 📷",
    "we still need one more speaker",
    "new beta is out, feedback welcome",
    "who's coming to the workshop?",
    "the slides are in the shared folder",
    "great turnout last night 🎉",
];

const WA_BODIES: &[&str] = &[
    "did you get the invite?",
    "we're all set for Sunday",
    "send me the address please",
    "the kids had such a good time",
    "I'll bring dessert 🍰",
    "is everyone ok with 6pm?",
    "look at this view 😍",
    "I've booked the table",
    "traffic is awful, running late",
    "can someone grab ice?",
    "the photos are in the album",
    "congrats!! 🎉🎉",
];

const SIGNAL_BODIES: &[&str] = &[
    "moved the keys to the shared vault",
    "new device linked, all good",
    "the mesh node is back up",
    "can we do the call on the 1st?",
    "reviewed the patch, one nit inline",
    "the trail is muddy but passable",
    "I'd rather not put that in email",
    "rotated the credentials just now",
    "call me when you get a chance",
    "the audit came back clean",
];

const SMS_BODIES: &[&str] = &[
    "Your verification code is 481-902. Do not share it.",
    "Your package will be delivered today between 2–4pm.",
    "Appointment confirmed for Tue 10:30. Reply C to cancel.",
    "Hey it's Sam — new number, save this one",
    "at the gate, can you buzz me in?",
    "prescription is ready for pickup",
    "Your ride is 3 minutes away.",
    "running 10 min late, start without me",
];

const IMESSAGE_BODIES: &[&str] = &[
    "did mom tell you about the cabin?",
    "I'm on the train, be there soon",
    "can you send me that recipe?",
    "look at this sunset 🌅",
    "the dog did something hilarious",
    "picking up groceries, need anything?",
    "I booked the tickets 🎟️",
    "how did the interview go?",
];

const LINKS: &[(&str, &str, &str)] = &[
    (
        "beeper-lite: a lighter Beeper client",
        "github.com",
        "GTK4 + libadwaita shell with a virtualized inbox and 6 bridged networks.",
    ),
    (
        "The case for local-first software",
        "inkandswitch.com",
        "Seven ideals for software that keeps working when the network doesn't.",
    ),
    (
        "Rust 1.99 release notes",
        "blog.rust-lang.org",
        "Async closures stabilise, faster incremental builds, and more.",
    ),
    (
        "A field guide to Wayland",
        "drewdevault.com",
        "What compositors actually do, and why your screenshot tool needs a portal.",
    ),
    (
        "Recipe: 30-minute miso ramen",
        "seriouseats.com",
        "A weeknight bowl with a broth that tastes like it took all day.",
    ),
    (
        "Hyprland 0.57: Lua config lands",
        "hyprland.org",
        "Dispatch syntax, per-monitor rules, and a new animation engine.",
    ),
];

const REACTIONS: &[&str] = &["❤️", "😂", "👍", "🎉", "🔥", "😮", "🙏", "👀"];

/// Plausible `info.blurhash` values for mock photo/video cards; they decode to
/// soft gradients painted while the (synthetic) image is "loading".
const BLURHASHES: &[&str] = &[
    "LEHV6nWB2yk8pyo0adR*.7kCMdnj",
    "L6PZfSi_.AyE_3t7t7R**0o#DgR4",
    "LKO2?U%2Tw=w]~RBVZRi};RPxuwH",
    "L5H2EC=PM+yV0g-mq.wG9c010J}I",
    "L8I}4~?b00Rj~qofM{of00t7IUof",
];

// ---------------------------------------------------------------------------
// MockBackend
// ---------------------------------------------------------------------------

pub struct MockBackend {
    chats: Vec<ChatSummary>,
    by_id: HashMap<String, ChatSummary>,
    accounts: Vec<AccountObject>,
    provisioner: Rc<dyn Provisioning>,
    next_id: std::cell::Cell<u64>,
    /// Messages sent in this session, per chat. Kept separate from the lazily
    /// generated timelines so reopening a chat still shows them.
    sent: std::cell::RefCell<HashMap<String, Vec<MessageObject>>>,
    /// Local edits/reactions/redactions keyed by message id, replayed when a
    /// chat's generated timeline is rebuilt on reopen.
    overrides: std::cell::RefCell<HashMap<u64, MessageOverride>>,
}

#[derive(Clone, Default)]
struct MessageOverride {
    body: Option<String>,
    edited: bool,
    deleted: bool,
    reactions: Option<Vec<Reaction>>,
}

impl MockBackend {
    pub fn new(count: usize) -> Rc<MockBackend> {
        let mut rng = Rng::new(0xB33F_E12A_9D5C_0042);
        let now = util::now_secs();
        let mut chats: Vec<ChatSummary> = Vec::with_capacity(count);
        let mut used_names: HashMap<String, u32> = HashMap::new();

        let networks = [
            (Network::WhatsApp, 29),
            (Network::IMessage, 22),
            (Network::Telegram, 16),
            (Network::Sms, 14),
            (Network::Signal, 13),
            (Network::Discord, 6),
        ];

        for i in 0..count {
            // pick a network from the weighted distribution
            let mut roll = rng.below(100) as u32;
            let mut network = Network::WhatsApp;
            for (n, w) in networks {
                if roll < w {
                    network = n;
                    break;
                }
                roll -= w;
            }

            let is_group = rng.chance(0.34);
            let name = if is_group {
                let pool = GROUP_NAMES
                    .iter()
                    .find(|(n, _)| *n == network)
                    .map(|(_, v)| *v)
                    .unwrap_or(&["Group"][..]);
                let named_after_member = rng.chance(0.25);
                let base = if named_after_member {
                    format!("{} {}", rng.pick(FIRST), rng.pick(LAST))
                } else {
                    rng.pick(pool).to_string()
                };
                // keep group titles distinguishable within a network: fall back
                // to another name from the pool before numbering anything
                let count = {
                    let entry = used_names.entry(format!("{network:?}{base}")).or_insert(0);
                    *entry += 1;
                    *entry
                };
                if count == 1 {
                    base
                } else if network == Network::Sms {
                    format!("{}, and {} others", phone(&mut rng), rng.range(2, 6))
                } else if named_after_member {
                    format!("{base} & {}", rng.pick(FIRST))
                } else {
                    let start = rng.below(pool.len() as u64) as usize;
                    let fresh = (0..pool.len())
                        .map(|step| pool[(start + step) % pool.len()])
                        .find(|candidate| {
                            used_names
                                .get(&format!("{network:?}{candidate}"))
                                .copied()
                                .unwrap_or(0)
                                == 0
                        });
                    match fresh {
                        Some(candidate) => {
                            used_names.insert(format!("{network:?}{candidate}"), 1);
                            candidate.to_string()
                        }
                        None => format!("{base} · {}", rng.pick(FIRST)),
                    }
                }
            } else {
                let name = format!("{} {}", rng.pick(FIRST), rng.pick(LAST));
                let entry = used_names.entry(format!("{network:?}{name}")).or_insert(0);
                *entry += 1;
                if *entry > 1 {
                    format!("{name} {}", *entry + 1)
                } else {
                    name
                }
            };

            let name = if network == Network::Sms && !is_group && rng.chance(0.55) {
                phone(&mut rng)
            } else {
                name
            };

            let id = format!("chat-{i:04}");
            let mut chat = ChatData::new(id.clone(), name, network);
            chat.is_dm = !is_group;
            chat.members = if is_group { rng.range(3, 42) as u32 } else { 2 };
            if is_group {
                chat.member_names = group_members(&id, chat.members);
            }
            chat.avatar_seed = hash64(&format!("{}{}", chat.name, i % 7));

            // recency: strictly decreasing, dense at the top and spreading out
            let i = i as i64;
            let minutes = 3 + i * 23 + (i * i) / 34 + rng.range(0, 240);
            chat.ts = now - minutes * 60;

            let unread = if i < 12 {
                rng.range(1, 4) as u32
            } else if rng.chance(0.31) {
                let r = rng.next();
                if r % 7 == 0 {
                    rng.range(8, 30) as u32
                } else if r % 3 == 0 {
                    1
                } else {
                    rng.range(2, 7) as u32
                }
            } else {
                0
            };
            chat.unread = unread;

            chat.archived = rng.chance(0.11);
            chat.low_priority = !chat.archived && rng.chance(0.045);
            chat.muted = rng.chance(0.13);
            chat.pinned = !chat.archived && rng.chance(0.018);
            chat.favorite = !chat.archived && rng.chance(0.012);
            chat.draft = !chat.archived && rng.chance(0.09);
            chat.mention = unread > 0 && rng.chance(0.14);

            // preview + last sender
            let own = rng.chance(0.32);
            let group_sender = if is_group {
                Some(format!("{}", rng.pick(FIRST)))
            } else {
                None
            };
            let base_body = pick_body(&mut rng, network);
            chat.preview = if chat.draft {
                format!("Draft: {}", rng.pick(OWN))
            } else if own {
                format!("You: {}", base_body)
            } else if let Some(s) = &group_sender {
                if rng.chance(0.55) {
                    format!("{s}: {base_body}")
                } else {
                    base_body.to_string()
                }
            } else {
                base_body.to_string()
            };
            chat.last_sender = group_sender.unwrap_or_else(|| chat.name.clone());

            chat.send_status = if own {
                match network {
                    Network::Discord => SendStatus::None,
                    Network::Sms => SendStatus::Sent,
                    _ if rng.chance(0.4) => SendStatus::Read,
                    _ => SendStatus::Delivered,
                }
            } else {
                SendStatus::None
            };

            // a couple of deliberately disconnected-style low priority rows
            chats.push(ChatSummary::new(chat));
        }

        // favourites float to the top of the grid and are recent
        let mut fav_seen = 0;
        for chat in &chats {
            if chat.data().favorite {
                fav_seen += 1;
                if fav_seen > 8 {
                    chat.modify(|c| c.favorite = false);
                }
            }
        }

        let mut by_id = HashMap::new();
        for chat in &chats {
            by_id.insert(chat.data().id.clone(), chat.clone());
        }

        // One row per bridge login, with the full bridge_state vocabulary so the
        // Accounts screen and its state chips can be exercised without a login.
        let mut accounts = Vec::new();
        let mut add = |network: Network,
                       display: &str,
                       state: AccountState,
                       bridge_id: &str,
                       login_id: &str,
                       username: Option<&str>,
                       message: Option<&str>| {
            let mut account = AccountData::new(network, display, state);
            account.bridge_id = bridge_id.into();
            account.login_id = login_id.into();
            account.username = username.map(str::to_owned);
            account.message = message.map(str::to_owned);
            account.raw_state = match state {
                AccountState::Connected => "CONNECTED",
                AccountState::Connecting => "CONNECTING",
                AccountState::Backfilling => "BACKFILLING",
                AccountState::TransientDisconnect => "TRANSIENT_DISCONNECT",
                AccountState::BadCredentials => "BAD_CREDENTIALS",
                AccountState::LoggedOut => "LOGGED_OUT",
                AccountState::UnknownError => "UNKNOWN_ERROR",
                AccountState::BridgeUnreachable => "BRIDGE_UNREACHABLE",
                AccountState::Starting => "STARTING",
                AccountState::Unconfigured => "UNCONFIGURED",
            }
            .into();
            accounts.push(AccountObject::new(account));
        };
        add(
            Network::IMessage,
            "Jon's iPhone",
            AccountState::Connected,
            "imessagego",
            "imessage-1",
            Some("jon@icloud.com"),
            None,
        );
        add(
            Network::Sms,
            "(415) 555-0142",
            AccountState::Connected,
            "gmessages",
            "gmessages-1",
            None,
            None,
        );
        add(
            Network::WhatsApp,
            "Jon Alvarez",
            AccountState::Connected,
            "whatsapp",
            "wa-1",
            Some("jonalvarez"),
            None,
        );
        add(
            Network::WhatsApp,
            "Jon (old phone)",
            AccountState::BadCredentials,
            "whatsapp",
            "wa-2",
            Some("jon.old"),
            Some("WhatsApp signed this device out. Reconnect to keep receiving messages."),
        );
        add(
            Network::Signal,
            "Jon · linked device",
            AccountState::TransientDisconnect,
            "signal",
            "signal-1",
            Some("jon.42"),
            Some("Temporary network blip — retrying automatically."),
        );
        add(
            Network::Telegram,
            "Jon",
            AccountState::Backfilling,
            "telegram",
            "tg-1",
            Some("jon"),
            Some("Importing the last 6 months of history."),
        );
        add(
            Network::Discord,
            "jon#4021",
            AccountState::BridgeUnreachable,
            "discordgo",
            "dc-1",
            Some("jon"),
            Some("Beeper's Discord bridge is unreachable right now."),
        );
        add(
            Network::Telegram,
            "Jon (work)",
            AccountState::Connecting,
            "telegram",
            "tg-2",
            Some("jon_work"),
            Some("Reaching Telegram…"),
        );
        add(
            Network::Other,
            "Work Slack",
            AccountState::UnknownError,
            "slackgo.TEAM-USER",
            "slack-1",
            Some("work"),
            Some("Slack returned an unexpected error. Restart the bridge to retry."),
        );
        add(
            Network::Other,
            "Instagram",
            AccountState::LoggedOut,
            "instagramgo",
            "ig-1",
            Some("jon.photos"),
            Some("This account was logged out."),
        );

        Rc::new(MockBackend {
            chats,
            by_id,
            accounts,
            provisioner: Rc::new(beeper_lite_core::provision::MockProvisioner::new()),
            next_id: std::cell::Cell::new(1_000_000),
            sent: std::cell::RefCell::new(HashMap::new()),
            overrides: std::cell::RefCell::new(HashMap::new()),
        })
    }

    fn next_msg_id(&self) -> u64 {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        id
    }
}

fn phone(rng: &mut Rng) -> String {
    let area = [415, 510, 646, 954, 312, 206, 787, 833][rng.below(8) as usize];
    format!("({area}) {}-{:04}", 555 + rng.below(100), rng.below(10_000))
}

/// Deterministic participant list for a group chat, used by composite avatars,
/// the timeline and the typing indicator so all three agree.
fn group_members(chat_id: &str, count: u32) -> Vec<String> {
    let mut rng = Rng::new(hash64(&format!("members-{chat_id}")));
    let mut names = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut guard = 0;
    while names.len() < count.min(5) as usize && guard < 60 {
        guard += 1;
        let name = format!("{} {}", rng.pick(FIRST), rng.pick(LAST));
        if seen.insert(name.clone()) {
            names.push(name);
        }
    }
    names
}

fn pick_body(rng: &mut Rng, network: Network) -> &'static str {
    match network {
        Network::Discord => rng.pick(DISCORD_BODIES),
        Network::Telegram => rng.pick(TELEGRAM_BODIES),
        Network::WhatsApp => rng.pick(WA_BODIES),
        Network::Signal => rng.pick(SIGNAL_BODIES),
        Network::Sms => rng.pick(SMS_BODIES),
        Network::IMessage | Network::Other => rng.pick(IMESSAGE_BODIES),
    }
}

impl Backend for MockBackend {
    fn account_name(&self) -> &str {
        "Jon"
    }

    fn accounts(&self) -> Vec<AccountObject> {
        self.accounts.clone()
    }

    fn chats(&self) -> Vec<ChatSummary> {
        self.chats.clone()
    }

    fn messages(&self, chat_id: &str) -> Vec<MessageObject> {
        let Some(chat) = self.by_id.get(chat_id) else {
            return Vec::new();
        };
        let data = chat.data();
        let now = util::now_secs();
        let mut rng = Rng::new(hash64(chat_id));
        let network = data.network;
        let is_group = !data.is_dm;
        let me = "You";
        let contact = data.name.clone();

        // group participants (stored at generation time so avatars agree)
        let members: Vec<String> = data.member_names.clone();

        let mut out: Vec<MessageObject> = Vec::new();
        let mut ts = now - 3 * 86_400 + rng.range(0, 5000);
        let mut last_sender: Option<String> = None;
        let mut last_body: Option<String> = None;
        let mut day = 0;

        while ts < now - 120 {
            // 30% chance of a system notice in group chats at the start of a day
            if is_group && rng.chance(0.12) {
                let who = members
                    .get(rng.below(members.len().max(1) as u64) as usize)
                    .cloned()
                    .unwrap_or_else(|| rng.pick(FIRST).to_string());
                let action = match rng.below(4) {
                    0 => "joined the chat",
                    1 => "changed the subject",
                    2 => "added a photo to the album",
                    _ => "pinned a message",
                };
                out.push(MessageObject::new(MsgData::text(
                    "System",
                    format!("{who} {action}"),
                    ts,
                    false,
                )));
            }

            let mine = rng.chance(if is_group { 0.34 } else { 0.42 });
            let sender = if mine {
                me.to_string()
            } else if is_group {
                let i = rng.below(members.len().max(1) as u64) as usize;
                members.get(i).cloned().unwrap_or_else(|| contact.clone())
            } else if network == Network::Sms && contact.starts_with('(') {
                contact.clone()
            } else {
                contact.clone()
            };

            let mut body = if matches!(network, Network::Discord) {
                rng.pick(DISCORD_BODIES).to_string()
            } else if mine {
                rng.pick(OWN).to_string()
            } else if rng.chance(0.35) {
                pick_body(&mut rng, network).to_string()
            } else {
                rng.pick(INCOMING).to_string()
            };

            // occasionally attach a link preview
            let mut preview = None;
            if rng.chance(0.055) {
                let (title, domain, desc) = LINKS[rng.below(LINKS.len() as u64) as usize];
                body = if mine {
                    format!("{body} — https://{domain}")
                } else {
                    format!("look at this https://{domain}")
                };
                preview = Some(LinkPreview {
                    title: title.into(),
                    domain: domain.into(),
                    description: desc.into(),
                    seed: rng.next(),
                    url: format!("https://{domain}"),
                    // Every other link in the mock has no OG image, so both
                    // card layouts can be exercised.
                    has_image: rng.chance(0.5),
                });
            }

            // Near "now" the mock skews towards photos so the timeline has a
            // consecutive-media gallery to exercise (and screenshot).
            let near_end = ts > now - 900;
            let media = if preview.is_none() && (rng.chance(0.06) || (near_end && rng.chance(0.72)))
            {
                match rng.below(4) {
                    0 => MediaKind::Image,
                    1 => MediaKind::Voice,
                    2 => MediaKind::Video,
                    _ => MediaKind::Image,
                }
            } else {
                MediaKind::None
            };

            let reply_to = if last_body.is_some() && rng.chance(0.16) {
                Some(ReplyRef {
                    sender: last_sender.clone().unwrap_or_else(|| contact.clone()),
                    excerpt: last_body.clone().unwrap_or_default(),
                })
            } else {
                None
            };

            let mut msg = MsgData::text(sender.clone(), body.clone(), ts, mine);
            // Stable per-content id so local overrides survive a reopen.
            msg.id = util::hash64(&format!("{chat_id}:{ts}:{mine}:{}", out.len()));
            msg.link_preview = preview;
            msg.media = media;
            if matches!(
                media,
                MediaKind::Image | MediaKind::Video | MediaKind::Voice
            ) {
                let kind = match media {
                    MediaKind::Image => "image",
                    MediaKind::Video => "video",
                    _ => "voice",
                };
                msg.media_id = Some(format!("mock-{kind}-{}", msg.id));
            }
            if matches!(media, MediaKind::Image | MediaKind::Video) {
                let pick = rng.below(BLURHASHES.len() as u64) as usize;
                msg.blurhash = Some(BLURHASHES[pick].to_string());
                msg.media_aspect = Some(if media == MediaKind::Video {
                    9.0 / 16.0
                } else {
                    0.72
                });
            }
            if media == MediaKind::Voice {
                // Matches the generated 12-second mock tone, so the waveform
                // progress and the duration label agree.
                msg.media_duration_ms = Some(12_000);
            }
            msg.reply_to = reply_to;
            msg.show_sender = is_group;
            if mine {
                msg.status = match network {
                    Network::Discord => SendStatus::None,
                    Network::Sms => SendStatus::Sent,
                    _ if ts < now - 3600 => SendStatus::Read,
                    _ => SendStatus::Delivered,
                };
            }

            let obj = MessageObject::new(msg);

            // reactions land on the previous message
            if network.supports_reactions() && rng.chance(0.14) {
                if let Some(prev) = out.last().cloned() {
                    let rebuilt = {
                        let prev_data = prev.data();
                        let mut msg = MsgData::text(
                            prev_data.sender.clone(),
                            prev_data.body.clone(),
                            prev_data.ts,
                            prev_data.is_me,
                        );
                        msg.id = prev_data.id;
                        msg.reactions = prev_data.reactions.clone();
                        // One to three distinct reactions, so multi-reaction
                        // messages (and the pill cluster) occur in the mock.
                        let mut used: Vec<String> = Vec::new();
                        for _ in 0..rng.range(1, 4) {
                            let emoji = rng.pick(REACTIONS).to_string();
                            if used.contains(&emoji) {
                                continue;
                            }
                            used.push(emoji.clone());
                            msg.reactions.push(Reaction {
                                emoji,
                                count: rng.range(1, 4) as u32,
                                mine: rng.chance(0.4),
                            });
                        }
                        msg.reply_to = prev_data.reply_to.clone();
                        msg.status = prev_data.status;
                        msg.link_preview = prev_data.link_preview.clone();
                        msg.media = prev_data.media;
                        msg.media_id = prev_data.media_id.clone();
                        msg.media_duration_ms = prev_data.media_duration_ms;
                        msg.blurhash = prev_data.blurhash.clone();
                        msg.media_aspect = prev_data.media_aspect;
                        msg.show_sender = prev_data.show_sender;
                        MessageObject::new(msg)
                    };
                    let n = out.len();
                    out[n - 1] = rebuilt;
                }
            }

            last_sender = Some(sender);
            last_body = Some(body);
            out.push(obj);

            // advance time, occasionally jumping a day
            ts += rng.range(90, 2600);
            if rng.chance(0.06) {
                day += 1;
                ts += 86_400;
                let _ = day;
            }
        }

        // Guarantee a back-to-back photo run near the tail so the gallery grid
        // is always exercised (and screenshot-able).
        if out.len() >= 8 {
            for offset in [7usize, 6usize] {
                let i = out.len() - offset;
                let mut d = out[i].data().clone();
                d.media = MediaKind::Image;
                d.media_id = Some(format!("mock-image-g{}-{i}", d.id));
                d.blurhash = Some(BLURHASHES[i % BLURHASHES.len()].to_string());
                d.media_aspect = Some(0.72);
                d.body = String::new();
                out[i] = MessageObject::new(d);
            }
        }

        // --- QA coverage guarantees -------------------------------------
        // The probe reports could not exercise edits, redactions, failed
        // sends, >4 reactions or multi-reaction messages because the mock
        // never produced them. Force one of each into every generated
        // timeline (never into media runs, so cards stay comparable).
        let n = out.len();
        if n >= 16 {
            let edit_at = n - 11;
            if !out[edit_at].data().is_me {
                // make it ours so the edit affordance is reachable
                let mut d = out[edit_at].data().clone();
                d.is_me = true;
                d.sender = "You".into();
                d.sender_seed = util::hash64("You");
                d.show_sender = false;
                d.status = SendStatus::Read;
                out[edit_at] = MessageObject::new(d);
            }
            let mut d = out[edit_at].data().clone();
            d.edited = true;
            d.body = format!("{} (updated)", d.body);
            out[edit_at] = MessageObject::new(d);

            let failed_at = n - 4;
            let mut d = out[failed_at].data().clone();
            if d.media == MediaKind::None && d.body.is_empty() {
                d.body = "this one didn't go through".into();
            }
            d.is_me = true;
            d.sender = "You".into();
            d.sender_seed = util::hash64("You");
            d.show_sender = false;
            d.status = SendStatus::Failed;
            out[failed_at] = MessageObject::new(d);

            let reacted_at = n - 9;
            let mut d = out[reacted_at].data().clone();
            d.reactions = vec![
                Reaction {
                    emoji: "❤️".into(),
                    count: 4,
                    mine: true,
                },
                Reaction {
                    emoji: "😂".into(),
                    count: 3,
                    mine: false,
                },
                Reaction {
                    emoji: "🎉".into(),
                    count: 2,
                    mine: false,
                },
                Reaction {
                    emoji: "👍".into(),
                    count: 5,
                    mine: true,
                },
                Reaction {
                    emoji: "😮".into(),
                    count: 1,
                    mine: false,
                },
                Reaction {
                    emoji: "🔥".into(),
                    count: 2,
                    mine: false,
                },
            ];
            out[reacted_at] = MessageObject::new(d);

            let deleted_at = n - 13;
            if !out[deleted_at].data().is_me {
                let mut d = out[deleted_at].data().clone();
                d.deleted = true;
                d.body = "Message deleted".into();
                d.reactions.clear();
                d.media = MediaKind::None;
                d.link_preview = None;
                out[deleted_at] = MessageObject::new(d);
            }
        }

        let sent_here = self
            .sent
            .borrow()
            .get(chat_id)
            .filter(|m| !m.is_empty())
            .cloned();

        // Make the timeline agree with the inbox preview. When we have sent
        // messages they *are* the tail, so rewriting the last generated message
        // would duplicate the sent body.
        if sent_here.is_none()
            && let Some(last) = out.last().cloned()
        {
            let d = last.data();
            let preview = data.preview.clone();
            let own = preview.starts_with("You: ");
            let body = preview
                .strip_prefix("You: ")
                .or_else(|| preview.strip_prefix("Draft: "))
                .map(|s| s.to_string())
                .unwrap_or_else(|| preview.clone());
            let sender = if own {
                "You".to_string()
            } else {
                data.last_sender.clone()
            };
            let mut m = MsgData::text(sender, body, last.ts(), own);
            m.id = d.id;
            m.reactions = d.reactions.clone();
            m.reply_to = d.reply_to.clone();
            m.link_preview = d.link_preview.clone();
            m.media = d.media;
            m.media_id = d.media_id.clone();
            m.media_duration_ms = d.media_duration_ms;
            m.blurhash = d.blurhash.clone();
            m.media_aspect = d.media_aspect;
            m.show_sender = d.show_sender;
            m.status = if own {
                match data.send_status {
                    SendStatus::None => SendStatus::Sent,
                    s => s,
                }
            } else {
                SendStatus::None
            };
            let n = out.len();
            out[n - 1] = MessageObject::new(m);
        }

        if let Some(sent) = sent_here {
            out.extend(sent);
        }

        // Replay local edits/reactions/redactions so they survive a reopen.
        let overrides = self.overrides.borrow().clone();
        if !overrides.is_empty() {
            for obj in &out {
                let id = obj.data().id;
                let Some(ov) = overrides.get(&id) else {
                    continue;
                };
                obj.update(|d| {
                    if let Some(body) = &ov.body {
                        d.body = body.clone();
                        d.edited = true;
                    }
                    if let Some(reactions) = &ov.reactions {
                        d.reactions = reactions.clone();
                    }
                    if ov.deleted {
                        d.deleted = true;
                        d.body = "Message deleted".into();
                        d.reactions.clear();
                        d.media = MediaKind::None;
                        d.link_preview = None;
                    }
                });
            }
        }

        out
    }

    fn react(&self, _chat_id: &str, msg: &MessageObject, emoji: &str) -> bool {
        let mut reactions = msg.data().reactions.clone();
        if let Some(r) = reactions.iter_mut().find(|r| r.emoji == emoji) {
            if r.mine {
                r.mine = false;
                r.count = r.count.saturating_sub(1);
            } else {
                r.mine = true;
                r.count += 1;
            }
        } else {
            reactions.push(Reaction {
                emoji: emoji.to_owned(),
                count: 1,
                mine: true,
            });
        }
        reactions.retain(|r| r.count > 0);
        msg.update(|d| d.reactions = reactions.clone());
        let id = msg.data().id;
        self.overrides.borrow_mut().entry(id).or_default().reactions = Some(reactions);
        true
    }

    fn edit(&self, _chat_id: &str, msg: &MessageObject, body: &str) -> bool {
        msg.update(|d| {
            d.body = body.to_owned();
            d.edited = true;
        });
        let id = msg.data().id;
        let mut o = self.overrides.borrow_mut();
        let entry = o.entry(id).or_default();
        entry.body = Some(body.to_owned());
        entry.edited = true;
        true
    }

    fn delete(&self, _chat_id: &str, msg: &MessageObject) -> bool {
        msg.update(|d| {
            d.deleted = true;
            d.body = "Message deleted".into();
            d.reactions.clear();
            d.media = MediaKind::None;
            d.link_preview = None;
        });
        let id = msg.data().id;
        self.overrides.borrow_mut().entry(id).or_default().deleted = true;
        true
    }

    fn send(&self, chat_id: &str, body: &str) -> MessageObject {
        let now = util::now_secs();
        let mut msg = MsgData::text("You", body, now, true);
        msg.id = self.next_msg_id();
        msg.show_sender = false;
        msg.status = SendStatus::Sending;
        let obj = MessageObject::new(msg);
        // Keep the same object in the timeline store: the delivery/read tick
        // updates in the UI (which mutates the shared glib object) then also
        // survive a reopen.
        self.sent
            .borrow_mut()
            .entry(chat_id.to_owned())
            .or_default()
            .push(obj.clone());
        if let Some(chat) = self.by_id.get(chat_id) {
            chat.modify(|c| {
                c.preview = format!("You: {body}");
                c.ts = now;
                c.unread = 0;
                c.mention = false;
                c.draft = false;
                c.send_status = SendStatus::Sending;
            });
        }
        obj
    }

    fn auto_reply(&self, chat_id: &str) -> (String, String) {
        let Some(chat) = self.by_id.get(chat_id) else {
            return ("Them".into(), "👍".into());
        };
        let data = chat.data();
        let mut rng = Rng::new(hash64(chat_id) ^ util::now_secs() as u64);
        let sender = if data.is_dm {
            data.name.clone()
        } else {
            format!("{} {}", rng.pick(FIRST), rng.pick(LAST))
        };
        let body = rng.pick(INCOMING).to_string();
        (sender, body)
    }

    fn typing_after_send(&self, chat_id: &str) -> Option<String> {
        let chat = self.by_id.get(chat_id)?;
        let data = chat.data();
        let mut rng = Rng::new(hash64(chat_id) ^ 0x7f);
        if rng.chance(0.15) {
            return None;
        }
        Some(pick_typing_member(&data, chat_id))
    }

    fn typing_member(&self, chat_id: &str) -> Option<String> {
        let chat = self.by_id.get(chat_id)?;
        let data = chat.data();
        Some(pick_typing_member(&data, chat_id))
    }

    fn provisioner(&self) -> Option<Rc<dyn Provisioning>> {
        Some(self.provisioner.clone())
    }

    fn participants(&self, chat_id: &str) -> Vec<String> {
        let Some(chat) = self.by_id.get(chat_id) else {
            return Vec::new();
        };
        let data = chat.data();
        if data.member_names.is_empty() {
            vec![data.name.clone()]
        } else {
            data.member_names.clone()
        }
    }

    fn shared_media(&self, chat_id: &str) -> Vec<GalleryItem> {
        let mut out: Vec<GalleryItem> = self
            .messages(chat_id)
            .iter()
            .filter_map(|m| m.data().gallery_item())
            .collect();
        out.reverse();
        out.truncate(18);
        out
    }

    fn media_file(&self, media_id: &str) -> Option<PathBuf> {
        if media_id.starts_with("mock-voice") {
            crate::media::mock_voice_file()
        } else if media_id.starts_with("mock-video") {
            crate::media::mock_video_file()
        } else {
            None
        }
    }
}

/// The person who is "typing": a real participant, never the group title.
fn pick_typing_member(data: &ChatData, chat_id: &str) -> String {
    if data.is_dm {
        return data.name.clone();
    }
    if !data.member_names.is_empty() {
        let idx = (hash64(chat_id) as usize) % data.member_names.len();
        return data.member_names[idx].clone();
    }
    data.last_sender.clone()
}

pub fn mock_backend(count: usize) -> Rc<dyn Backend> {
    MockBackend::new(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sent_message_persists_and_updates_the_inbox_row() {
        let backend = MockBackend::new(40);
        let chat = backend
            .chats()
            .into_iter()
            .find(|c| !c.data().archived)
            .expect("mock chat");
        let id = chat.data().id.clone();
        let before = backend.messages(&id);
        let before_len = before.len();

        let sent = backend.send(&id, "hello QA");
        assert_eq!(sent.data().status, SendStatus::Sending);

        // 1. The timeline store gained the message; reopening sees it.
        let after = backend.messages(&id);
        assert_eq!(after.len(), before_len + 1);
        let last = after.last().expect("timeline tail");
        assert_eq!(last.data().body, "hello QA");
        assert!(last.data().is_me);
        assert_eq!(last.data().id, sent.data().id);

        // 2. Inbox preview, timestamp, unread and outgoing tick follow.
        let d = chat.data();
        assert_eq!(d.preview, "You: hello QA");
        assert_eq!(d.unread, 0);
        assert_eq!(d.send_status, SendStatus::Sending);
        assert!(
            backend
                .chats()
                .iter()
                .all(|c| c.data().archived || c.data().ts <= d.ts),
            "the sent chat moves to the top of a recency sort"
        );

        // 3. The message object is shared with the store, so the delivered
        //    tick applied by the UI survives a reopen.
        sent.set_status(SendStatus::Delivered);
        let reopened = backend.messages(&id);
        assert_eq!(
            reopened.last().unwrap().data().status,
            SendStatus::Delivered
        );
    }

    #[test]
    fn sending_does_not_lose_the_generated_history() {
        let backend = MockBackend::new(8);
        let chat = backend.chats().into_iter().find(|c| !c.data().is_dm);
        let Some(chat) = chat else {
            return;
        };
        let id = chat.data().id.clone();
        let before = backend.messages(&id);
        assert!(before.len() > 8);
        backend.send(&id, "after");
        let after = backend.messages(&id);
        assert_eq!(after.len(), before.len() + 1);
        assert_eq!(after.last().unwrap().data().body, "after");
        // The sent message is appended once, not spliced over the history.
        assert_eq!(after.iter().filter(|m| m.data().body == "after").count(), 1);
    }
}
